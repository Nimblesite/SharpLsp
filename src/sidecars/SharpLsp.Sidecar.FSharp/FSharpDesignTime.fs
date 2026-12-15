/// Per-framework FCS options for an F# project, read from MSBuild's design-time
/// build: the F# compiler task reports the exact command line it would run for ONE
/// target framework — its defines, references and globbed sources — without
/// compiling, and each reference MSBuild resolved from a project reference names the
/// framework of that project it picked. Implements [NETFX-PROJECTS-FSHARP].
module SharpLsp.Sidecar.FSharp.FSharpDesignTime

open System
open System.Collections.Immutable
open System.Diagnostics
open System.IO
open System.Text.Json
open System.Threading
open System.Threading.Tasks
open System.Xml.Linq
open FSharp.Compiler.CodeAnalysis
open Serilog
open SharpLsp.Sidecar.Common

/// A project reference MSBuild resolved for one framework: the assembly path its `-r:`
/// gives the compiler, the project that assembly is built from, and the framework of that
/// project MSBuild picked. [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
type ResolvedReference =
    { Assembly: string
      Project: string
      Framework: string }

/// What a loaded project answers from: changed as one value, so no request pairs one
/// framework's name with another's options.
[<NoComparison; NoEquality>]
type ProjectAnswer =
    {
        Active: string option
        Options: FSharpProjectOptions
        /// A failed SDK evaluation cannot authorize diagnostics from fallback inputs. [DIAG-TRUTH-GUARANTEES]
        SdkError: string option
    }

/// One loaded F# project and, when it targets several frameworks, the one it answers from.
[<NoComparison; NoEquality>]
type FSharpProjectEntry =
    {
        Path: string
        /// Every framework, in `<TargetFrameworks>` order; empty for a single-target project.
        Frameworks: string list
        Answer: Signal<ProjectAnswer>
        /// Options already built, per framework.
        ByFramework: Signal<ImmutableDictionary<string, FSharpProjectOptions>>
        /// The project references MSBuild resolved for each framework built.
        Resolved: Signal<ImmutableDictionary<string, ResolvedReference list>>
    }

    /// The framework it answers from, when it targets several.
    member entry.Active = entry.Answer.Value.Active

    /// The options it answers from.
    member entry.Options = entry.Answer.Value.Options

    /// Why MSBuild could not answer for it.
    member entry.SdkError = entry.Answer.Value.SdkError

/// The design-time targets after which the compiler task has reported its arguments.
let private designTimeTargets =
    [ "ResolveAssemblyReferencesDesignTime"
      "ResolveProjectReferencesDesignTime"
      "ResolvePackageDependenciesDesignTime"
      "FindReferenceAssembliesForReferences"
      "_GenerateCompileDependencyCache"
      "BeforeBuild"
      "BeforeCompile"
      "CoreCompile" ]

/// Report the command line without compiling. `NonExistentFile` keeps CoreCompile from
/// being skipped as up to date, which would report nothing at all.
let private designTimeProperties (framework: string) =
    [ $"TargetFramework={framework}"
      "DesignTimeBuild=true"
      "SkipCompilerExecution=true"
      "ProvideCommandLineArgs=true"
      "BuildProjectReferences=false"
      @"NonExistentFile=__NonExistentSubDir__\__NonExistentFile__" ]

/// How long one evaluation or design-time build may take.
let private msbuildTimeout = TimeSpan.FromMinutes 3.0

/// Flags whose value is a path the compiler resolves against the project directory.
let private pathFlags = [ "-o:"; "--out:"; "-r:"; "--reference:"; "--doc:"; "--pdb:"; "--keyfile:" ]

let private startInfo (fsprojPath: string) (arguments: string list) =
    let info = DotnetProcess.StartInfo(NativePaths.DirectoryOf fsprojPath)

    for argument in [ "msbuild"; fsprojPath; "-nologo"; "-m:1"; "-nodeReuse:false" ] @ arguments do
        info.ArgumentList.Add argument

    info

let private stopProcess (proc: Process) =
    try
        proc.Kill(entireProcessTree = true)
        proc.WaitForExit(10_000) |> ignore
    with ex ->
        Log.Debug(ex, "Could not stop an MSBuild design-time build")

/// MSBuild's own account of a failure, on one line: the error lines it wrote, else
/// everything it wrote. A warning printed first — a state-file race, say — is not why
/// it failed, and a reason spread over several log lines hides the error behind it.
let private failureReason (exitCode: int) (detail: string) (text: string) =
    let lines =
        $"{detail}\n{text}".Split([| '\r'; '\n' |], StringSplitOptions.RemoveEmptyEntries)
        |> Array.map _.Trim()
        |> Array.filter (String.IsNullOrEmpty >> not)

    let errors =
        lines
        |> Array.filter (fun line -> line.Contains(": error ", StringComparison.OrdinalIgnoreCase))

    let shown = if errors.Length > 0 then errors else lines
    $"exit {exitCode}: {String.Join(' ', shown)}"

/// Cancel `build` once `fsprojPath` is gone, until `watch` ends: MSBuild can wait forever
/// on a project removed while it builds, as a test fixture is when its suite ends.
/// [DIAG-LSP-REFRESH]
let private cancelWhenRemoved (fsprojPath: string) (build: CancellationTokenSource) (watch: CancellationToken) =
    task {
        try
            while File.Exists fsprojPath do
                do! Task.Delay(100, watch)

            build.Cancel()
        with :? OperationCanceledException ->
            ()
    }

/// MSBuild's output once it exits within `deadline`, else stopped and `stopped ()` as why.
let private finishMsbuild (proc: Process) (deadline: CancellationToken) (stopped: unit -> string) =
    task {
        let output = proc.StandardOutput.ReadToEndAsync deadline
        let error = proc.StandardError.ReadToEndAsync deadline

        try
            do! proc.WaitForExitAsync deadline
            let! text = output
            let! detail = error
            return if proc.ExitCode = 0 then Ok text else Error(failureReason proc.ExitCode detail text)
        with :? OperationCanceledException ->
            stopProcess proc
            return Error(stopped ())
    }

/// Wait for MSBuild, stopping it when it overruns, its project is removed, or the caller
/// gives up. The removal watch ends before its token sources are disposed.
let private awaitMsbuild (proc: Process) (fsprojPath: string) (ct: CancellationToken) =
    task {
        use timeout = CancellationTokenSource.CreateLinkedTokenSource ct
        timeout.CancelAfter msbuildTimeout
        use watch = new CancellationTokenSource()
        let removal = cancelWhenRemoved fsprojPath timeout watch.Token

        let stopped () =
            if File.Exists fsprojPath then "MSBuild did not finish in time"
            else "MSBuild project was removed during the design-time build"

        let! outcome = finishMsbuild proc timeout.Token stopped
        watch.Cancel()
        do! removal
        return outcome
    }

/// Run `dotnet msbuild` on the project; its standard output, or why it failed.
let private runMsbuild (fsprojPath: string) (arguments: string list) (ct: CancellationToken) =
    task {
        try
            match Process.Start(startInfo fsprojPath arguments) with
            | null -> return Error "Could not start dotnet msbuild"
            | started ->
                use proc = started
                return! awaitMsbuild proc fsprojPath ct
        with ex ->
            Log.Debug(ex, "Could not start dotnet msbuild for {Project}", fsprojPath)
            return Error $"Could not start dotnet msbuild: {ex.Message}"
    }

/// The JSON document MSBuild prints for `-getProperty` / `-getItem`.
let private parseJson (text: string) =
    let start = text.IndexOf '{'
    if start < 0 then None else Some(JsonDocument.Parse(text.Substring start))

let private splitFrameworks (value: string) =
    value.Split(';', StringSplitOptions.RemoveEmptyEntries ||| StringSplitOptions.TrimEntries)
    |> Array.distinct
    |> List.ofArray

let private propertyOf (document: JsonDocument) (name: string) =
    match document.RootElement.TryGetProperty "Properties" with
    | true, properties ->
        match properties.TryGetProperty name with
        | true, value -> value.GetString() |> Option.ofObj
        | _ -> None
    | _ -> None

/// Whether the project file itself declares `<TargetFrameworks>`: the cheap test that
/// decides whether MSBuild is asked at all.
let declaresTargetFrameworks (fsprojPath: string) =
    ProjectXml.Read(fsprojPath).Match((fun document -> document), raise).Descendants(XName.Get "TargetFrameworks")
    |> Seq.isEmpty
    |> not

/// The evaluated `<TargetFrameworks>`, in declared order; the lone `<TargetFramework>`
/// of a project that declares no plural.
let private declaredFrameworks (document: JsonDocument) =
    [ "TargetFrameworks"; "TargetFramework" ]
    |> List.tryPick (propertyOf document >> Option.map splitFrameworks >> Option.filter (List.isEmpty >> not))
    |> Option.defaultValue []

/// The evaluated `<TargetFrameworks>`, in declared order — a single `<TargetFramework>`
/// alone in its list.
let evaluateTargetFrameworks (fsprojPath: string) (ct: CancellationToken) =
    task {
        let! run = runMsbuild fsprojPath [ "-getProperty:TargetFrameworks"; "-getProperty:TargetFramework" ] ct

        return
            run
            |> Result.bind (fun text ->
                match parseJson text |> Option.map declaredFrameworks with
                | Some frameworks when not frameworks.IsEmpty -> Ok frameworks
                | _ -> Error "MSBuild reported no TargetFrameworks")
    }

/// The `name` items MSBuild printed for `-getItem:<name>`.
let private itemsNamed (name: string) (document: JsonDocument) =
    match document.RootElement.TryGetProperty "Items" with
    | true, items ->
        match items.TryGetProperty name with
        | true, found -> found.EnumerateArray() |> List.ofSeq
        | _ -> []
    | _ -> []

/// One metadata value of an item; none when it is absent or empty.
let private metadataOf (item: JsonElement) (name: string) =
    match item.TryGetProperty name with
    | true, value -> value.GetString() |> Option.ofObj |> Option.filter (String.IsNullOrWhiteSpace >> not)
    | _ -> None

let private itemIdentities (item: string) (document: JsonDocument) =
    itemsNamed item document |> List.choose (fun arg -> metadataOf arg "Identity") |> Array.ofList

/// The `Compile` items MSBuild evaluated for the project, in project order, as absolute
/// paths: globs expanded and Exclude/Remove/Condition/imports applied. The design-time
/// compile reports the same files in its command line, so both agree; unlike the design-time
/// build this is a static evaluation, so it carries no generated `obj` sources.
/// Implements [NETFX-PROJECTS-FSHARP].
let compileSources (fsprojPath: string) (ct: CancellationToken) : Task<Result<string array, string>> =
    task {
        let! run = runMsbuild fsprojPath [ "-getItem:Compile" ] ct
        let directory = NativePaths.DirectoryOf fsprojPath

        return
            run
            |> Result.bind (fun text ->
                let missing = Error $"MSBuild reported no Compile items for {NativePaths.NameOf fsprojPath}"

                match parseJson text with
                | Some document ->
                    let items = itemIdentities "Compile" document
                    if items.Length > 0 then Ok items else missing
                | None -> missing)
            |> Result.map (fun items -> items |> Array.map (fun source -> NativePaths.Resolve(directory, source)))
    }

/// The compiler's references that MSBuild resolved from project references, read from the
/// very items its `-r:` arguments are made of.
let private resolvedReferences (directory: string) (document: JsonDocument) =
    itemsNamed "ReferencePathWithRefAssemblies" document
    |> List.choose (fun item ->
        match metadataOf item "ReferenceSourceTarget", metadataOf item "MSBuildSourceProjectFile", metadataOf item "NearestTargetFramework" with
        | Some "ProjectReference", Some project, Some framework ->
            metadataOf item "Identity"
            |> Option.map (fun assembly ->
                { Assembly = NativePaths.Resolve(directory, assembly)
                  Project = NativePaths.Resolve(directory, project)
                  Framework = framework })
        | _ -> None)

/// The arguments the compiler task reported as `item` for `framework` of `projectPath`,
/// exactly as the build would pass them, and the project references among them with the
/// framework of each MSBuild picked: `FscCommandLineArgs` of an F# project,
/// `CscCommandLineArgs` of a C# one.
let compilerArgs (item: string) (projectPath: string) (framework: string) (ct: CancellationToken) =
    task {
        let arguments =
            [ yield! designTimeProperties framework |> List.map (sprintf "-p:%s")
              yield! designTimeTargets |> List.map (sprintf "-t:%s")
              $"-getItem:{item}"
              "-getItem:ReferencePathWithRefAssemblies" ]

        let! run = runMsbuild projectPath arguments ct
        let directory = NativePaths.DirectoryOf projectPath

        return
            run
            |> Result.bind (fun text ->
                match parseJson text |> Option.map (fun document -> itemIdentities item document, resolvedReferences directory document) with
                | Some(args, references) when args.Length > 0 -> Ok(args, references)
                | _ -> Error $"the design-time build of {framework} reported no compiler arguments")
    }

/// The F# compiler's arguments for `framework`, and the project references among them.
let commandLineArgs (fsprojPath: string) (framework: string) (ct: CancellationToken) =
    compilerArgs "FscCommandLineArgs" fsprojPath framework ct

/// A path-valued flag with its path made absolute; any other flag unchanged.
let private absoluteFlag (directory: string) (arg: string) =
    FSharpProjectLoading.flagValue pathFlags arg
    |> Option.map (fun (flag, path) -> flag + NativePaths.Resolve(directory, path))
    |> Option.defaultValue arg

/// Flags the build passes for its console log that an editor must not: `--flaterrors`
/// folds each message onto one line, joining its lines with U+001D, so every message the
/// server publishes, and every quick fix that reads one, loses its line breaks.
let private consoleOnlyFlags = set [ "--flaterrors" ]

/// FCS options from `framework`'s compiler command line: flags stay options, the rest are
/// sources. They carry a project id of their own, so FCS keeps one builder per project AND
/// framework: the build another project reads and the build this one answers from coexist
/// instead of evicting each other. [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let optionsFromArgs (checker: FSharpChecker) (fsprojPath: string) (framework: string) (args: string array) =
    let directory = NativePaths.DirectoryOf fsprojPath
    let isSource (arg: string) = not (arg.StartsWith '-')
    let isFlag (arg: string) = not (isSource arg || consoleOnlyFlags.Contains arg)
    let sources = args |> Array.filter isSource |> Array.map (fun source -> NativePaths.Resolve(directory, source))
    let flags = args |> Array.filter isFlag |> Array.map (absoluteFlag directory)

    { checker.GetProjectOptionsFromCommandLineArgs(fsprojPath, flags) with
        SourceFiles = sources
        ProjectId = Some $"{fsprojPath}|{framework}" }

/// The options for `framework`, built once and remembered with the project references
/// MSBuild resolved for it.
let optionsForFramework (checker: FSharpChecker) (entry: FSharpProjectEntry) (framework: string) ct =
    task {
        match entry.ByFramework.Value.TryGetValue framework with
        | true, options -> return Ok options
        | _ ->
            let! compiled = commandLineArgs entry.Path framework ct

            return
                compiled
                |> Result.map (fun (args, references) ->
                    let options = optionsFromArgs checker entry.Path framework args
                    entry.Resolved.Set(framework, references)
                    entry.ByFramework.Set(framework, options)
                    options)
    }

let private entryOf path frameworks answer =
    { Path = path
      Frameworks = frameworks
      Answer = Signal answer
      ByFramework = Signal ImmutableDictionary.Empty
      Resolved = Signal ImmutableDictionary.Empty }

let private singleTarget (options: FSharpProjectOptions) (path: string) =
    entryOf path [] { Active = None; Options = options; SdkError = None }

/// The framework `options` were built for, when they are one of `entry`'s MSBuild builds.
let frameworkOf (entry: FSharpProjectEntry) (options: FSharpProjectOptions) =
    entry.ByFramework.Value
    |> Seq.tryPick (fun build -> if obj.ReferenceEquals(build.Value, options) then Some build.Key else None)

/// The framework `entry` answers from, when its options are one of MSBuild's builds.
let builtFramework (entry: FSharpProjectEntry) = frameworkOf entry entry.Options

/// A project answering from MSBuild's options for `built`, with `frameworks` to switch
/// between — none for a single-target project; when MSBuild cannot report that
/// framework's arguments, fallback options retain ownership but cannot authorize diagnostics.
let private builtEntry checker fallback path (frameworks: string list) (built: string) ct =
    task {
        let answer = { Active = List.tryHead frameworks; Options = fallback; SdkError = None }
        let entry = entryOf path frameworks answer

        match! optionsForFramework checker entry built ct with
        | Ok options -> entry.Answer.Value <- { answer with Options = options }
        | Error reason ->
            entry.Answer.Value <- { answer with SdkError = Some reason }
            Log.Warning("F# project {Path} compiler inputs unavailable: {Reason}", path, reason)

        return entry
    }

/// Whether the project references a C# project: MSBuild alone knows which build of it
/// the framework compiles against. [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES]
let private readsCSharp (fsprojPath: string) =
    FSharpProjectLoading.referencedProjects ".csproj" fsprojPath |> Seq.isEmpty |> not

/// Restore `path` again when packages it restored have left the disk: MSBuild trusts the
/// build's assets cache, so it would report compiler arguments that reference none of
/// them, and FCS cannot check a file without its core library. [DIAG-RESTORE]
let private restoreWhenStale (path: string) ct =
    task {
        match FSharpAssets.missingPackages path with
        | [] -> ()
        | missing ->
            Log.Information("F# project {Path} restores: {Count} restored packages are gone, {Package} first", path, missing.Length, missing.Head)

            match! runMsbuild path [ "-t:Restore" ] ct with
            | Ok _ -> Log.Information("F# project {Path} restored", path)
            | Error reason -> Log.Warning("F# project {Path} could not restore: {Reason}", path, reason)
    }

let private loadSdkEntry checker options path useSdk ct =
    task {
        match! evaluateTargetFrameworks path ct with
        | Ok frameworks when frameworks.Length > 1 -> return! builtEntry checker options path frameworks frameworks.Head ct
        | Ok [ framework ] when useSdk -> return! builtEntry checker options path [] framework ct
        | Ok _ -> return singleTarget options path
        | Error reason ->
            Log.Warning("F# project {Path}: target frameworks unknown: {Reason}", path, reason)
            return entryOf path [] { Active = None; Options = options; SdkError = Some reason }
    }

/// Restored projects use the SDK's compile items and reference assemblies, including
/// single-target projects. [DIAG-CATEGORIES-COMPILER] [DIAG-RESTORE]
let loadEntryWithRestore
    (checker: FSharpChecker)
    (fallback: string -> CancellationToken -> Task<FSharpProjectOptions>)
    (path: string)
    autoRestore
    ct
    =
    task {
        if autoRestore then do! restoreWhenStale path ct
        let! options = fallback path ct
        let useSdk = readsCSharp path || File.Exists(NativePaths.ProjectAssetsFile path)
        if useSdk || declaresTargetFrameworks path then
            return! loadSdkEntry checker options path useSdk ct
        else
            return singleTarget options path
    }

/// Owning-file loads keep their established missing-package recovery contract. [DIAG-RESTORE]
let loadEntry checker fallback path ct =
    loadEntryWithRestore checker fallback path true ct
