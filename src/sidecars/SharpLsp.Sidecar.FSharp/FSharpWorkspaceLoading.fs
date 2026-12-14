/// Workspace loading and replacement: turning projects, solutions, and scripts into
/// the loaded F# project graph, and clearing it when a selection has no F# projects.
/// [DIAG-RESTORE]
module SharpLsp.Sidecar.FSharp.FSharpWorkspaceLoading

open System
open System.IO
open System.Threading
open System.Threading.Tasks
open FSharp.Compiler.CodeAnalysis
open Serilog
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.Common.Solutions
open SharpLsp.Sidecar.FSharp.FSharpOwningEpoch
open SharpLsp.Sidecar.FSharp.FSharpWorkspace

let private activateWorkspace
    (state: FSharpWorkspaceState)
    (options: FSharpProjectOptions)
    (path: string)
    (kind: string)
    =
    state.ProjectOptions <- Some options
    state.IsLoaded <- true
    let files = String.Join(", ", options.SourceFiles |> Array.map NativePaths.NameOf)
    Log.Debug("F# {Kind} loaded from {Path} with files: [{Files}]", kind, path, files)

/// Drop rebuildable caches without stalling the caller on a blocking Gen2/LOH GC.
/// Used on every workspace replacement so reloads stay fast while still releasing
/// stale builders, entities, XML docs, read digests and emitted C# references (#713).
/// [SIDECAR-PROCESS-MEMORY]
let private clearCaches (state: FSharpWorkspaceState) =
    state.Entities.Clear()
    state.Reads.Clear()
    FSharpCSharpReferences.clearEmitted state.CSharpBuilds
    Hover.FSharpXmlDocFiles.clear ()
    state.Checker.InvalidateAll()

/// Release all rebuildable caches (FCS builders, IL module readers, entity cache,
/// Roslyn C# reference compilations, XML docs, read digests) and aggressively compact
/// Gen2 + LOH back to the OS. Used by budget trims when memory exceeds the soft limit (#713).
/// [SIDECAR-PROCESS-MEMORY]
let internal releaseCaches (state: FSharpWorkspaceState) =
    clearCaches state
    state.Checker.ClearLanguageServiceRootCachesAndCollectAndFinalizeAllTransients()
    Supervision.QuietCompaction.Compact()

/// Drop the previous graph and its compiler caches before installing a replacement.
/// [SIDECAR-PROCESS-MEMORY] [PERF-PROGRESSIVE-LOAD]
let private clearWorkspace (state: FSharpWorkspaceState) =
    let hadGraph = state.ProjectOptions.IsSome || not state.Projects.IsEmpty
    state.LastLoadWasEmpty <- true
    state.ProjectOptions <- None
    state.IsLoaded <- false
    state.Projects.Clear()
    state.References.Clear()
    state.CompileSources.Clear()
    if hadGraph then
        clearCaches state
    else
        FSharpCSharpReferences.clearEmitted state.CSharpBuilds
        state.Entities.Clear()
        state.Reads.Clear()
    state.CSharpBuilds.Clear()

/// Bound concurrent SDK processes on large solutions. [PERF-PROGRESSIVE-LOAD]
let private evaluateProjects (state: FSharpWorkspaceState) (files: string array) autoRestore ct =
    task {
        let concurrency = Math.Clamp(Environment.ProcessorCount, 2, 4)
        use slots = new SemaphoreSlim(concurrency)
        let fallback path ct = buildProjectOptions state path ct
        let loaded = ref 0
        let loadOne path =
            task {
                do! slots.WaitAsync(ct: CancellationToken)
                try
                    let! entry = FSharpDesignTime.loadEntryWithRestore state.Checker fallback path autoRestore ct
                    Messages.LoadProgress.Report("loaded", path, Interlocked.Increment(&loaded.contents), files.Length)
                    return entry
                finally
                    slots.Release() |> ignore
            }
        return! files |> Array.map loadOne |> Task.WhenAll
    }

/// Load every project, retaining declaration order for the primary project.
let private loadProjects (state: FSharpWorkspaceState) (fsprojFiles: string array) autoRestore ct =
    task {
        if fsprojFiles.Length = 0 then
            // A folder with no F# project is a valid workspace: each script in it
            // answers from its own context. [SCRIPT-DEGRADE] [SCRIPT-DETECT]
            clearWorkspace state
            Log.Debug("F# workspace has no F# projects")
            return Ok()
        else
            try
                let! entries = evaluateProjects state fsprojFiles autoRestore ct
                clearWorkspace state
                state.LastLoadWasEmpty <- false

                for entry in entries do
                    let key = NativePaths.NormalizeFullPath entry.Path
                    state.Projects[key] <- entry
                    state.References[key] <- FSharpProjectGraph.fsharpReferences entry.Path

                for entry in entries do
                    match FSharpDesignTime.builtFramework entry with
                    | Some framework -> do! prepareReferencedBuilds state entry framework ct
                    | None -> ()

                Log.Debug("F# workspace loaded {Count} project(s); {Path} is primary", entries.Length, fsprojFiles[0])
                activateWorkspace state entries[0].Options fsprojFiles[0] "workspace"
                return Ok()
            with ex ->
                return Error ex.Message
    }

let private logScriptDiagnostics (scriptPath: string) (diagnostics: FSharp.Compiler.Diagnostics.FSharpDiagnostic seq) =
    diagnostics
    |> Seq.iter (fun diagnostic ->
        Log.Debug("F# script option diagnostic for {Path}: {Message}", scriptPath, diagnostic.Message))

let private loadScript (state: FSharpWorkspaceState) scriptPath ct =
    task {
        let source = readSource state scriptPath
        let! options, diagnostics = FSharpProjectLoading.scriptOptions state.Checker state.ScriptArguments scriptPath source ct
        logScriptDiagnostics scriptPath diagnostics
        clearWorkspace state
        state.LastLoadWasEmpty <- false
        activateWorkspace state options scriptPath "script"
        return Ok()
    }

let private loadDiscoveredProject (state: FSharpWorkspaceState) (discovered: Result<string array, string>) autoRestore ct =
    task {
        match discovered with
        | Error message ->
            Log.Debug("F# workspace diagnostic: {Message}", message)
            return Error message
        | Ok projectFiles ->
            match! loadProjects state projectFiles autoRestore ct with
            | Ok() -> return Ok()
            | Error message ->
                Log.Debug("F# workspace load failed: {Message}", message)
                return Error message
    }

/// Record which of `path`'s F# projects a C# project references. [ANALYZERS-TRUTH]
let private recordCrossLanguageReferences (state: FSharpWorkspaceState) (path: string) ct =
    task {
        let! referenced = CrossLanguageReferences.OfAsync(path, ct)
        state.CrossLanguage <- referenced
    }

/// Load a project, solution, workspace directory, or self-describing script.
let loadProjectWithCancellation (state: FSharpWorkspaceState) (path: string) (ct: CancellationToken) =
    task {
        try
            beginReplacement state
            if File.Exists(path) && FSharpProjectLoading.isScriptPath path then
                return! loadScript state (NativePaths.NormalizeFullPath path) ct
            else
                do! recordCrossLanguageReferences state path ct
                let! discovered = FSharpProjectLoading.discoverFsprojFiles path ct
                return! loadDiscoveredProject state discovered true ct
        with ex ->
            Log.Debug(ex, "F# workspace load failed")
            return Error ex.Message
    }

let loadProject (state: FSharpWorkspaceState) (path: string) =
    loadProjectWithCancellation state path CancellationToken.None

let private restoreWorkspaceInputs projects autoRestore ct =
    task {
        if not autoRestore then return Ok()
        else
            let! result = WorkspaceRestore.EnsureProjectsAsync(projects, ct)
            return result.Match((fun _ -> Ok()), Error)
    }

/// Explicit workspace opens restore stale SDK inputs before compiler creation. [DIAG-RESTORE]
let loadWorkspaceWithCancellation (state: FSharpWorkspaceState) path autoRestore ct =
    task {
        beginReplacement state
        if FSharpProjectLoading.isScriptPath path then
            return! loadProjectWithCancellation state path ct
        else
            do! recordCrossLanguageReferences state path ct
            let! discovered = FSharpProjectLoading.discoverFsprojFiles path ct
            match discovered with
            | Error message -> return Error message
            | Ok projects ->
                match! restoreWorkspaceInputs projects autoRestore ct with
                | Error message -> return Error message
                | Ok () -> return! loadDiscoveredProject state (Ok projects) autoRestore ct
    }
