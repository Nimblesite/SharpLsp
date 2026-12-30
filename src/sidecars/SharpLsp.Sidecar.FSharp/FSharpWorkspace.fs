/// Manages the F# workspace and preserves its public semantic-query API.
module SharpLsp.Sidecar.FSharp.FSharpWorkspace

open System
open System.Collections.Immutable
open System.IO
open System.Threading
open System.Threading.Tasks
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.EditorServices
open FSharp.Compiler.Symbols
open FSharp.Compiler.Text
open Serilog
open SharpLsp.Sidecar.Common

/// Definition result: file path + start line/col + end line/col (0-based).
type DefinitionLocation =
    { FilePath: string
      Line: int
      Character: int
      EndLine: int
      EndCharacter: int }

/// The namespace each item of a file's completion must open, if any, and the 0-based
/// line the completion was asked on: what resolving an item turns into its `open`.
/// [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN]
[<NoComparison; NoEquality>]
type PendingOpens =
    { FilePath: string
      Line: int
      Namespaces: string option array }

/// The limits, in bytes, on the memory the sidecar holds. [SIDECAR-PROCESS-MEMORY]
type MemoryBudget = { SoftBytes: int64; HardBytes: int64 }

/// The root of everything the F# sidecar remembers. Each member is a signal of an immutable
/// value, or a compiler object that owns its own caches and lives exactly as long as the
/// root. Implements [SHARPLSP-ARCHITECTURE-STATE].
type FSharpWorkspaceState() =
    inherit SidecarState()

    let overlays = SidecarState.ByPath<string>()
    let reads = SidecarState.ByPath<string>()

    let readDocument filePath =
        async {
            let! ct = Async.CancellationToken
            let! source = FSharpWorkspaceRuntime.tryReadSourceAsync overlays filePath ct |> Async.AwaitTask
            FSharpWorkspaceRuntime.recordRead reads filePath source
            return source |> Option.map SourceText.ofString
        }

    let checker = FSharpWorkspaceRuntime.createOverlayAwareChecker readDocument

    /// The compiler, reading live buffers.
    member _.Checker = checker

    /// Live editor buffers keyed by canonical absolute file path.
    member _.Overlays = overlays

    /// A digest of the source the compiler last read, by file. [HOVER-FSHARP-OVERLAY]
    member _.Reads = reads

    member val ProjectOptions = Signal<FSharpProjectOptions option>(None)
    member val IsLoaded = Signal false

    /// A valid selected workspace may have no F# projects; old projects must be retired.
    member val LastLoadWasEmpty = Signal false

    /// What scripts are resolved from. [SCRIPT-FSX-OPTIONS]
    member val internal Scripts = FSharpScriptPackages.Scripts(checker)

    /// The workspace generation, advanced at the start of every replacement so a
    /// background owner adoption begun earlier can tell its workspace is gone. An adoption
    /// commits while holding it, so the two never interleave.
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]
    member val Epoch = Signal 0L

    /// The owning-project loads in flight by owner and generation, so a burst of edits loads
    /// once and a replacement never reuses the previous load.
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]
    member val OwningLoads = SidecarState.ByPath<Lazy<Task>>()

    /// Every loaded project, keyed by its project file. [NETFX-PROJECTS-FSHARP]
    member val Projects = SidecarState.ByPath<FSharpDesignTime.FSharpProjectEntry>()

    /// The F# projects each loaded project references, read once at load.
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
    member val References = SidecarState.ByPath<string list>()

    /// The C# projects loaded projects reference, compiled in memory, by project and framework.
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES]
    member val CSharpBuilds: FSharpCSharpReferences.CSharpBuilds = SidecarState.ByPath<FSharpCSharpReferences.CSharpBuild>()

    /// The live text of each C# source the editor holds open and has edited, by path.
    /// [DEFINITION-CROSSLANG]
    member val CSharpBuffers: FSharpCSharpReferences.CSharpBuffers = SidecarState.ByPath<string>()

    /// The Compile items MSBuild evaluated per project, cached until a reload: the
    /// project-change watcher reloads the workspace, which clears this, so a changed
    /// .fsproj is re-evaluated once, and ownership lookups never spawn MSBuild per
    /// request. Lazy, so concurrent first lookups share ONE evaluation. [NETFX-PROJECTS-FSHARP]
    member val CompileSources = SidecarState.ByPath<Lazy<Task<Result<string array, string>>>>()

    /// The framework references of a project MSBuild cannot answer for, read once.
    member val internal FrameworkReferences = lazy (FSharpProjectLoading.frameworkReferenceArgs ())

    /// Every referenced assembly's public entities, by assembly file: built once,
    /// rebuilt when that file changes. [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN]
    member val Entities = EntityCache()

    /// The documentation files hovers have read. [HOVER-FSHARP-RENDERING]
    member val XmlDocs = Hover.FSharpXmlDocFiles.XmlDocs()

    /// The pending opens of the completions last listed.
    member val PendingOpens = Signal(OfferedLists<PendingOpens>(0L, ImmutableArray.Empty))

    /// The edits behind the code actions last offered.
    member val PendingEdits = FSharpPendingEdits.PendingEdits()

    /// Whose turn it is to run the linter. [DIAG-CATEGORIES-ANALYZER]
    member val internal LintTurn = new SemaphoreSlim(1, 1)

    /// The memory limits in force, once the first check has read them. [SIDECAR-PROCESS-MEMORY]
    member val Budget = Signal<MemoryBudget option>(None)

/// Create a new workspace with an overlay-aware FSharpChecker.
let create () = FSharpWorkspaceState()

/// The project that compiles `filePath`, if any loaded project does.
let internal projectOf (state: FSharpWorkspaceState) (filePath: string) =
    state.Projects.Value.Values
    |> Seq.tryFind (fun entry -> (FSharpWorkspaceRuntime.tryProjectSourcePath state.Paths entry.Options filePath).IsSome)

/// The value `table` holds for `key`, if any.
let private valueAt (table: Signal<ImmutableDictionary<string, 'T>>) (key: string) =
    match table.Value.TryGetValue key with
    | true, value -> Some value
    | _ -> None

/// The value `table` holds for the project file `project`, however it is spelled.
let private lookup (table: Signal<ImmutableDictionary<string, 'T>>) (project: string) =
    valueAt table (NativePaths.NormalizeFullPath project)

/// The project references MSBuild resolved for `options`, when they are one of their
/// project's MSBuild builds.
let private resolvedFor (state: FSharpWorkspaceState) (options: FSharpProjectOptions) =
    lookup state.Projects options.ProjectFileName
    |> Option.bind (fun entry -> FSharpDesignTime.frameworkOf entry options |> Option.bind (valueAt entry.Resolved))
    |> Option.defaultValue []

/// The builds of loaded F# projects that MSBuild resolved the project references of
/// `options` to, each once its options are built. FCS keeps one builder per project and
/// framework, so a build read here and the one its project answers from coexist.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let private referencedBuilds (state: FSharpWorkspaceState) (options: FSharpProjectOptions) : FSharpProjectGraph.ReferencedBuild list =
    resolvedFor state options
    |> List.choose (fun reference ->
        lookup state.Projects reference.Project
        |> Option.bind (fun referenced -> valueAt referenced.ByFramework reference.Framework)
        |> Option.map (fun build -> { Reference = reference.Assembly; Options = build }))

/// The C# projects compiled in memory for the project references of `options`, each read
/// under the `-r:` MSBuild wrote. [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES]
let private referencedAssemblies (state: FSharpWorkspaceState) (options: FSharpProjectOptions) =
    resolvedFor state options
    |> List.choose (FSharpCSharpReferences.tryFind state.CSharpBuilds)
    |> List.choose FSharpCSharpReferences.referencedProject

/// `options` with the loaded F# projects and the C# projects it references wired in, in
/// memory. [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let internal wired (state: FSharpWorkspaceState) (options: FSharpProjectOptions) =
    let current = lookup state.Projects >> Option.map _.Options
    let referencesOf = lookup state.References >> Option.defaultValue []
    FSharpProjectGraph.wireGraph state.Paths (referencedAssemblies state) current referencesOf (referencedBuilds state) options

let private readsFromDll (entry: FSharpDesignTime.FSharpProjectEntry) (reference: FSharpDesignTime.ResolvedReference) (reason: string) =
    Log.Warning("F# project {Path} reads {Reference} from its DLL: {Reason}", entry.Path, reference.Project, reason)

/// Build, once, each build of a loaded F# project that MSBuild resolved `entry`'s project
/// references to under `framework`, then theirs, and compile each C# project among them,
/// so a reference reads its build in memory from the first request on. A build MSBuild
/// cannot report leaves its reference on the DLL.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let rec internal prepareReferencedBuilds
    (state: FSharpWorkspaceState)
    (entry: FSharpDesignTime.FSharpProjectEntry)
    (framework: string)
    (ct: CancellationToken)
    : Task<unit> =
    task {
        for reference in valueAt entry.Resolved framework |> Option.defaultValue [] do
            match lookup state.Projects reference.Project with
            | Some referenced when not (referenced.ByFramework.Value.ContainsKey reference.Framework) ->
                match! FSharpDesignTime.optionsForFramework state.Checker referenced reference.Framework ct with
                | Ok _ -> do! prepareReferencedBuilds state referenced reference.Framework ct
                | Error reason -> readsFromDll entry reference reason
            | None when FSharpCSharpReferences.isCSharpProject reference.Project ->
                match! FSharpCSharpReferences.prepare state.CSharpBuilds [] reference ct with
                | Ok _ -> ()
                | Error reason -> readsFromDll entry reference reason
            | _ -> ()
    }

/// The restore failure of a failed-restore F# project whose folder contains `filePath`,
/// when no loaded project compiles it. [DIAG-RESTORE]
let internal restoreFailureForFile (state: FSharpWorkspaceState) (filePath: string) =
    match state.RestoreFailures.Value with
    | null -> None
    | failures ->
        failures
        |> Seq.tryPick (fun pair ->
            if NativePaths.HasExtension(pair.Key, ".fsproj")
               && NativePaths.IsWithin(NativePaths.DirectoryOf pair.Key, filePath) then
                Some pair.Value
            else
                None)

/// The options that compile `filePath`: the workspace's when they do, which keeps them
/// authoritative for the primary project; else the owning project's; else the workspace's
/// (never when `filePath` sits under a project whose restore failed).
let internal optionsFor (state: FSharpWorkspaceState) (filePath: string) =
    let compiles (options: FSharpProjectOptions) =
        (FSharpWorkspaceRuntime.tryProjectSourcePath state.Paths options filePath).IsSome

    let fallback primary =
        if (restoreFailureForFile state filePath).IsSome then None else primary

    let own =
        match state.ProjectOptions.Value with
        | Some primary when compiles primary -> Some primary
        | primary -> projectOf state filePath |> Option.map _.Options |> Option.orElseWith (fun () -> fallback primary)

    own |> Option.map (wired state)

/// Every loaded project's own options but the workspace's — a script or a lone
/// project has no other.
let private otherProjectOptions (state: FSharpWorkspaceState) =
    let isWorkspaces (options: FSharpProjectOptions) =
        state.ProjectOptions.Value
        |> Option.exists (fun own -> state.Paths.AreEqual(own.ProjectFileName, options.ProjectFileName))

    state.Projects.Value.Values |> Seq.map _.Options |> Seq.filter (isWorkspaces >> not) |> List.ofSeq

/// Each file once, in the order given.
let private distinctFiles (files: string seq) =
    Linq.Enumerable.DistinctBy(files, Func<_, _>(NativePaths.NormalizeFullPath), NativePaths.Comparer)
    |> Array.ofSeq

/// Every loaded project's options, the workspace's first — the ordered owners of
/// every source document. A script or lone project has just the workspace's.
let internal projectOptions (state: FSharpWorkspaceState) : FSharpProjectOptions list =
    Option.toList state.ProjectOptions.Value @ otherProjectOptions state

/// Every source file of every loaded project, the workspace's first, each once. Only a
/// rename by identity — from the other language, with no F# file to anchor on — walks
/// them all.
let internal allSourceFiles (state: FSharpWorkspaceState) : string array =
    projectOptions state |> Seq.collect _.SourceFiles |> distinctFiles

/// True when `options` read `project` in memory, directly or through another project.
[<TailCall>]
let rec private readsInMemory (paths: PathIdentity) (project: string) (options: FSharpProjectOptions) =
    options.ReferencedProjects
    |> Array.exists (function
        | FSharpReferencedProject.FSharpReference(_, referenced) ->
            paths.AreEqual(referenced.ProjectFileName, project)
            || readsInMemory paths project referenced
        | _ -> false)

/// The projects a project-wide query anchored on `filePath` spans: the project that
/// compiles it, then every loaded project that reads that one IN MEMORY — through
/// whichever build of it MSBuild picked — which sees its current source. A project still
/// reading it as a DLL — its build could not be produced — sees it as last built, and
/// checking every project of a large solution on every request stalled the whole server.
/// The first query checks each reader once; the checker keeps every builder, so the next
/// re-checks nothing. [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let internal queryScope (state: FSharpWorkspaceState) (filePath: string) : FSharpProjectOptions list =
    match optionsFor state filePath with
    | None -> []
    | Some own ->
        let reads (options: FSharpProjectOptions) =
            not (state.Paths.AreEqual(options.ProjectFileName, own.ProjectFileName))
            && readsInMemory state.Paths own.ProjectFileName options

        own :: (state.Projects.Value.Values |> Seq.map (fun entry -> wired state entry.Options) |> Seq.filter reads |> List.ofSeq)

/// Every source file of the scope anchored on `filePath`, each once: what references and
/// rename walk ([REFERENCES-FSHARP-FIND]).
let internal scopeSourceFiles (state: FSharpWorkspaceState) (filePath: string) : string array =
    queryScope state filePath |> Seq.collect _.SourceFiles |> distinctFiles

/// The file a query about `symbol` anchors on: its declaration, when a loaded project
/// compiles that file; otherwise the file it was used in.
let internal anchorOf (state: FSharpWorkspaceState) (symbol: FSharpSymbol) (usedIn: string) =
    symbol.DeclarationLocation
    |> Option.map (fun range -> range.FileName)
    |> Option.filter (fun declared -> (projectOf state declared).IsSome)
    |> Option.defaultValue usedIn

/// Every build of the project that compiles `filePath`, wired: the one it answers from and
/// each framework's, since another project may read a build it does not answer from.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let private buildsCompiling (state: FSharpWorkspaceState) (filePath: string) =
    let byFramework =
        projectOf state filePath
        |> Option.map (fun entry -> entry.ByFramework.Value.Values |> Seq.map (wired state) |> List.ofSeq)
        |> Option.defaultValue []

    Option.toList (optionsFor state filePath) @ byFramework

/// Invalidate `normalizedPath` in every build that compiles it and the checker has built. A
/// build not yet built reads the live buffer when it is, so it has nothing stale; notifying it
/// built it on the request pump first, which stalled every request behind it (#678).
let private invalidate (state: FSharpWorkspaceState) normalizedPath =
    for options in buildsCompiling state normalizedPath do
        match FSharpWorkspaceRuntime.tryProjectSourcePath state.Paths options normalizedPath with
        | Some projectPath when FSharpWorkspaceRuntime.holdsBuilder state.Checker options <> Some false ->
            FSharpWorkspaceRuntime.notifyFileChanged state.Checker projectPath options
        | _ -> ()

/// Record the editor's in-memory buffer and invalidate the file in every build that
/// compiles it, unless the buffer is unedited and the compiler already read that very
/// text: opening a file must not re-check its project and every project using it.
/// [HOVER-FSHARP-OVERLAY]
let applyDidChange (state: FSharpWorkspaceState) (filePath: string) (newText: string) =
    let normalizedPath = NativePaths.NormalizeFullPath filePath

    let edited =
        match state.Overlays.Value.TryGetValue normalizedPath with
        | true, previous -> not (String.Equals(previous, newText, StringComparison.Ordinal))
        | _ -> false

    state.Overlays.Set(normalizedPath, newText)

    if edited || not (FSharpWorkspaceRuntime.alreadyRead state.Reads normalizedPath newText) then
        invalidate state normalizedPath

/// Drop the editor buffer for `filePath` (the file's didClose) and invalidate the
/// builds that compile it, so the next check reads the file from disk again — the
/// overlay must not outlive its document ([HOVER-FSHARP-OVERLAY]).
let removeOverlay (state: FSharpWorkspaceState) (filePath: string) =
    let normalizedPath = NativePaths.NormalizeFullPath filePath
    state.Overlays.Remove normalizedPath
    invalidate state normalizedPath

/// Read the live overlay when present, otherwise the source on disk.
let internal readSource (state: FSharpWorkspaceState) (filePath: string) : string =
    match FSharpWorkspaceRuntime.tryReadSource state.Overlays filePath with
    | Some text -> text
    | None ->
        let normalizedPath = NativePaths.NormalizeFullPath filePath
        raise (FileNotFoundException("F# source file was not found.", normalizedPath))

let internal readSourceWithCancellation (state: FSharpWorkspaceState) (filePath: string) ct =
    task {
        let! source = FSharpWorkspaceRuntime.tryReadSourceAsync state.Overlays filePath ct
        return source |> Option.defaultWith (fun () ->
            raise (FileNotFoundException("F# source file was not found.", NativePaths.NormalizeFullPath filePath)))
    }

/// Resolve a request path to the spelling held in project options.
let internal projectFilePath (state: FSharpWorkspaceState) (filePath: string) : string =
    match optionsFor state filePath with
    | Some options -> FSharpWorkspaceRuntime.projectSourcePath state.Paths options filePath
    | None -> NativePaths.NormalizeFullPath filePath

/// The one raw per-file FCS check; version deliberately remains the literal 0.
let internal parseAndCheckOnceWithCancellation (state: FSharpWorkspaceState) filePath options (ct: CancellationToken) =
    task {
        let! input = FSharpWorkspaceRuntime.tryReadSourceAsync state.Overlays filePath ct
        let source = input |> Option.defaultValue String.Empty
        ct.ThrowIfCancellationRequested()

        let! parseResults, checkAnswer =
            FSharpCompilerCall.run state.Checker options (state.Checker.ParseAndCheckFileInProject(filePath, 0, SourceText.ofString source, options)) ct

        return parseResults, checkAnswer, source
    }

let private interpretAnswer
    (parseResults: FSharpParseFileResults)
    (checkAnswer: FSharpCheckFileAnswer)
    (source: string)
    =
    match checkAnswer with
    | FSharpCheckFileAnswer.Succeeded checkResults -> Some(parseResults, checkResults, source)
    | FSharpCheckFileAnswer.Aborted ->
        Log.Debug("[F# Check] aborted; parse diagnostics: {@Diagnostics}", parseResults.Diagnostics)
        None

/// A script no loaded project or script compiles: it is never project-owned, so it
/// checks in its own context, with or without a workspace. [SCRIPT-DETECT] (GitHub #497)
let internal isLooseScript (state: FSharpWorkspaceState) (filePath: string) =
    FSharpProjectLoading.isScriptPath filePath
    && not (optionsFor state filePath |> Option.exists (fun options -> (FSharpWorkspaceRuntime.tryProjectSourcePath state.Paths options filePath).IsSome))

/// Check a loose script under the options its own directives resolve. [SCRIPT-FSX-OPTIONS]
let private checkLooseScript (state: FSharpWorkspaceState) (filePath: string) ct =
    task {
        let! options, _, _, _ = FSharpProjectLoading.scriptOptionsFromEditor state.Scripts state.Overlays filePath ct
        let! parseResults, checkAnswer, source = parseAndCheckOnceWithCancellation state filePath options ct
        return interpretAnswer parseResults checkAnswer source
    }

let internal checkFileWithParseWithCancellation (state: FSharpWorkspaceState) (filePath: string) ct =
    task {
        if isLooseScript state filePath then
            return! checkLooseScript state filePath ct
        elif not state.IsLoaded.Value then
            return None
        else
            let projectPath = projectFilePath state filePath

            match optionsFor state projectPath with
            | None -> return None
            | Some options ->
                let! parseResults, checkAnswer, source = parseAndCheckOnceWithCancellation state projectPath options ct
                return interpretAnswer parseResults checkAnswer source
    }

let internal checkFileWithParse state filePath =
    checkFileWithParseWithCancellation state filePath CancellationToken.None

let internal checkFileWithSource state filePath source (ct: CancellationToken) =
    task {
        if isLooseScript state filePath then
            let! options, _ = FSharpProjectLoading.scriptOptions state.Scripts filePath source ct
            let! parseResults, checkAnswer =
                FSharpCompilerCall.run state.Checker options (state.Checker.ParseAndCheckFileInProject(filePath, 0, SourceText.ofString source, options)) ct
            return interpretAnswer parseResults checkAnswer source
        elif not state.IsLoaded.Value then
            return None
        else
            let projectPath = projectFilePath state filePath

            match optionsFor state projectPath with
            | None -> return None
            | Some options ->
                let! parseResults, checkAnswer =
                    FSharpCompilerCall.run state.Checker options (state.Checker.ParseAndCheckFileInProject(projectPath, 0, SourceText.ofString source, options)) ct
                return interpretAnswer parseResults checkAnswer source
    }

let internal checkFileWithCancellation (state: FSharpWorkspaceState) (filePath: string) ct =
    task {
        let! result = checkFileWithParseWithCancellation state filePath ct
        return result |> Option.map (fun (_, check, source) -> check, source)
    }

let internal checkFile state filePath =
    checkFileWithCancellation state filePath CancellationToken.None

let internal parseFsprojAssemblyName path =
    FSharpProjectLoading.parseFsprojAssemblyName path

/// Forget `entry` once it fails or is cancelled, so a later request retries; the
/// value-matched removal never discards an evaluation a reload stored since. It runs
/// as the evaluation completes, before its creator resumes, so a caller that saw the
/// failure retries rather than meeting it again.
let private forgetFailure (state: FSharpWorkspaceState) key (entry: Lazy<Task<Result<string array, string>>>) =
    entry.Value.ContinueWith(
        (fun (evaluated: Task<Result<string array, string>>) ->
            if not (evaluated.Status = TaskStatus.RanToCompletion && Result.isOk evaluated.Result) then
                state.CompileSources.Update(fun held ->
                    match held.TryGetValue key with
                    | true, current when Object.ReferenceEquals(current, entry) -> held.Remove key
                    | _ -> held)
                |> ignore),
        TaskContinuationOptions.ExecuteSynchronously
    )
    |> ignore

/// The Compile items MSBuild evaluated for the project, in project order, cached until a
/// reload. Failures are forgotten so a later request retries; a reload always re-evaluates.
/// The cache is keyed by the project file's last write as well as its path, so an edit
/// to the project — "Add F# Source File" inserting an item, say — is evaluated afresh
/// at once, never answered from the evaluation it replaced. [NETFX-PROJECTS-FSHARP]
/// [SE-FSHARP-SYMBOLS]
let internal compileSources (state: FSharpWorkspaceState) (fsprojPath: string) (ct: CancellationToken) =
    let written = File.GetLastWriteTimeUtc(fsprojPath).Ticks
    let key = $"{NativePaths.NormalizeFullPath fsprojPath}|{written}"
    let created = lazy (FSharpDesignTime.compileSources fsprojPath ct)
    let entry = state.CompileSources.GetOrAdd(key, created)

    if obj.ReferenceEquals(entry, created) then
        forgetFailure state key entry

    entry.Value

/// The project's Compile items when they are anything but the files under its folder, else
/// none: the Solution Explorer then lists the folder without waiting on MSBuild, whose
/// evaluation would hold every other request behind it. [SE-FSHARP-SYMBOLS]
let internal linkedCompileSources (state: FSharpWorkspaceState) (fsprojPath: string) (ct: CancellationToken) =
    if FSharpProjectLoading.linksSources fsprojPath then
        compileSources state fsprojPath ct
    else
        Task.FromResult(Ok [||])

/// Fallback FCS options built from MSBuild's evaluated Compile items and the sidecar's
/// framework references; the design-time build replaces these when it can answer. An
/// evaluation failure is logged with MSBuild's reason, never silently empty.
/// [NETFX-PROJECTS-FSHARP]
let internal buildProjectOptions (state: FSharpWorkspaceState) (fsprojPath: string) (ct: CancellationToken) =
    task {
        let! sources = compileSources state fsprojPath ct

        let resolved =
            match sources with
            | Ok items -> items
            | Error reason ->
                Log.Warning("F# project {Path} Compile items unavailable: {Reason}", fsprojPath, reason)
                [||]

        return FSharpProjectLoading.buildProjectOptions state.Checker state.FrameworkReferences.Value fsprojPath resolved
    }

let getHover (state: FSharpWorkspaceState) filePath line character =
    FSharpSemanticNavigation.getHover state.XmlDocs (checkFileWithParse state) filePath line character

/// Whole-project results for `projects` — a query's scope, or its head alone — one after
/// another: checking them concurrently starved the thread pool and took five times as
/// long once the builders were warm. Empty until a workspace loads.
let internal checkAllWithCancellation (state: FSharpWorkspaceState) (projects: FSharpProjectOptions list) ct =
    task {
        let results = ResizeArray<FSharpCheckProjectResults>()

        if state.IsLoaded.Value then
            for (options: FSharpProjectOptions) in projects do
                let! checkedProject = FSharpCompilerCall.run state.Checker options (state.Checker.ParseAndCheckProject options) ct
                results.Add checkedProject

        return List.ofSeq results
    }

let internal isSymbolInProject (state: FSharpWorkspaceState) (symbol: FSharpSymbol) =
    FSharpSemanticNavigation.isSymbolInProject state.Paths state.ProjectOptions.Value symbol

let private mapLocation (location: FSharpSemanticNavigation.NavigationLocation) =
    { FilePath = location.FilePath
      Line = location.Line
      Character = location.Character
      EndLine = location.EndLine
      EndCharacter = location.EndCharacter }

/// Convert an FCS range to a zero-based definition location.
let rangeToLocation range =
    FSharpSemanticNavigation.rangeToLocation range |> Option.map mapLocation

let internal getSymbolUse checkResults source line character =
    FSharpSemanticNavigation.getSymbolUse checkResults source line character

let private mapNavigation (operation: Task<FSharpSemanticNavigation.NavigationLocation option>) =
    task {
        let! result = operation
        return result |> Option.map mapLocation
    }

/// Where an external symbol is declared: in the C# source compiled in memory, when a C#
/// project of the workspace declares it. [DEFINITION-CROSSLANG]
let private external (state: FSharpWorkspaceState) =
    FSharpCSharpReferences.tryLocate state.CSharpBuilds state.CSharpBuffers

let getDefinition state filePath line character =
    FSharpSemanticNavigation.getDefinitionIn (external state) (checkFile state) filePath line character
    |> mapNavigation

let getTypeDefinition state filePath line character =
    FSharpSemanticNavigation.getTypeDefinitionIn (external state) (checkFile state) filePath line character
    |> mapNavigation

let getDeclaration state filePath line character =
    FSharpSemanticNavigation.getDeclarationIn (external state) (checkFile state) filePath line character
    |> mapNavigation

