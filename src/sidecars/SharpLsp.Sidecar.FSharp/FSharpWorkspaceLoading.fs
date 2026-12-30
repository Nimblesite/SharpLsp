/// Workspace loading and replacement: turning projects, solutions, and scripts into
/// the loaded F# project graph, and clearing it when a selection has no F# projects.
/// [DIAG-RESTORE]
module SharpLsp.Sidecar.FSharp.FSharpWorkspaceLoading

open System
open System.Collections.Generic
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
    state.ProjectOptions.Value <- Some options
    state.IsLoaded.Value <- true
    let files = String.Join(", ", options.SourceFiles |> Array.map NativePaths.NameOf)
    Log.Debug("F# {Kind} loaded from {Path} with files: [{Files}]", kind, path, files)

/// Forget what the loaded graph cached outside the compiler: referenced entities, read
/// digests and the C# reference builds it emitted. [SIDECAR-PROCESS-MEMORY]
let private clearGraphCaches (state: FSharpWorkspaceState) =
    state.Entities.Clear()
    state.Reads.Clear()
    FSharpCSharpReferences.clearEmitted state.CSharpBuilds

/// A budget trim: release every rebuildable cache (the graph's, the XML docs, the
/// compiler's builders and module readers), then collect and compact every generation
/// so the memory goes back to the OS (#713). The one place that pays for a collection.
/// [SIDECAR-PROCESS-MEMORY]
let internal releaseCaches (state: FSharpWorkspaceState) =
    clearGraphCaches state
    state.XmlDocs.Clear()
    state.Checker.ClearLanguageServiceRootCachesAndCollectAndFinalizeAllTransients()
    Supervision.QuietCompaction.Compact()

/// Drop the previous graph and its compiler caches before installing a replacement.
/// It forces no collection: every reload waits here, and the collector and the quiet
/// compaction reclaim what it drops. [SIDECAR-PROCESS-MEMORY] [PERF-PROGRESSIVE-LOAD]
let private clearWorkspace (state: FSharpWorkspaceState) =
    let hadGraph = state.ProjectOptions.Value.IsSome || not state.Projects.Value.IsEmpty
    state.LastLoadWasEmpty.Value <- true
    state.ProjectOptions.Value <- None
    state.IsLoaded.Value <- false
    state.RestoreFailures.Value <- null
    state.Projects.Clear()
    state.References.Clear()
    state.CompileSources.Clear()
    clearGraphCaches state
    state.CSharpBuilds.Clear()
    if hadGraph then
        state.XmlDocs.Clear()
        state.Checker.InvalidateAll()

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
                    state.Report("loaded", path, Interlocked.Increment(&loaded.contents), files.Length)
                    return entry
                finally
                    slots.Release() |> ignore
            }
        return! files |> Array.map loadOne |> Task.WhenAll
    }

/// Load every project, retaining declaration order for the primary project.
let private loadProjects
    (state: FSharpWorkspaceState)
    (fsprojFiles: string array)
    (failures: IReadOnlyDictionary<string, string> option)
    autoRestore
    ct
    =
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
                state.LastLoadWasEmpty.Value <- false
                state.RestoreFailures.Value <- Option.toObj failures

                for entry in entries do
                    let key = NativePaths.NormalizeFullPath entry.Path
                    state.Projects.Set(key, entry)
                    state.References.Set(key, FSharpProjectGraph.fsharpReferences entry.Path)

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
        let! options, diagnostics = FSharpProjectLoading.scriptOptions state.Scripts scriptPath source ct
        logScriptDiagnostics scriptPath diagnostics
        clearWorkspace state
        state.LastLoadWasEmpty.Value <- false
        activateWorkspace state options scriptPath "script"
        return Ok()
    }

let private loadDiscoveredProject
    (state: FSharpWorkspaceState)
    (discovered: Result<string array, string>)
    (failures: IReadOnlyDictionary<string, string> option)
    autoRestore
    ct
    =
    task {
        match discovered with
        | Error message ->
            Log.Debug("F# workspace diagnostic: {Message}", message)
            return Error message
        | Ok projectFiles ->
            let ordered = ProjectLoadOrder.Order(projectFiles, state.ActiveDocument.Value)
            match! loadProjects state ordered failures autoRestore ct with
            | Ok() -> return Ok()
            | Error message ->
                Log.Debug("F# workspace load failed: {Message}", message)
                return Error message
    }

/// Record which of `path`'s F# projects a C# project references. [ANALYZERS-TRUTH]
let private recordCrossLanguageReferences (state: FSharpWorkspaceState) (path: string) ct =
    task {
        let! referenced = CrossLanguageReferences.OfAsync(path, ct)
        state.CrossLanguage.Value <- referenced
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
                return! loadDiscoveredProject state discovered None true ct
        with ex ->
            Log.Debug(ex, "F# workspace load failed")
            return Error ex.Message
    }

let loadProject (state: FSharpWorkspaceState) (path: string) =
    loadProjectWithCancellation state path CancellationToken.None

let private restoreWorkspaceInputs (state: FSharpWorkspaceState) (projects: string array) autoRestore ct =
    task {
        if not autoRestore then return Ok None
        else
            let! result = WorkspaceRestore.RestoreRootsAsync(state, projects, Array.empty, ct)
            return result.Match((fun failures -> Ok(if failures.Count > 0 then Some failures else None)), Error)
    }

let private isRestored (failures: IReadOnlyDictionary<string, string> option) (project: string) =
    match failures with
    | Some failed -> not (failed.ContainsKey project)
    | None -> true

/// Explicit workspace opens restore stale SDK inputs before compiler creation, isolating
/// projects whose restore failed so healthy projects still load. [DIAG-RESTORE]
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
                let ordered = ProjectLoadOrder.Order(projects, state.ActiveDocument.Value)
                match! restoreWorkspaceInputs state ordered autoRestore ct with
                | Error message -> return Error message
                | Ok failures ->
                    let healthy = ordered |> Array.filter (isRestored failures)
                    return! loadDiscoveredProject state (Ok healthy) failures autoRestore ct
    }
