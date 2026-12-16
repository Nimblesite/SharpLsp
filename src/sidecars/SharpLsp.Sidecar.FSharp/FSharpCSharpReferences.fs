/// The C# projects an F# project references, compiled in memory with Roslyn. MSBuild's
/// design-time build reports the C# compiler's command line for the build MSBuild picked,
/// Roslyn compiles it, and FCS reads the metadata-only assembly it emits under the very
/// `-r:` MSBuild wrote: a C# project nobody built still resolves, a saved C# edit reaches
/// F# on the next check without a build, and definition lands in the C# source. The C#
/// projects it references in turn are compiled the same way. When MSBuild cannot report
/// the command line, the reference stands on its DLL and the log says why. While Roslyn
/// cannot emit, FCS reads the DLL too, and definition still lands in the source.
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES] and
/// [DEFINITION-CROSSLANG] (GitHub #313).
module SharpLsp.Sidecar.FSharp.FSharpCSharpReferences

open System
open System.Collections.Immutable
open System.IO
open System.Threading
open System.Threading.Tasks
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Symbols
open Microsoft.CodeAnalysis
open Microsoft.CodeAnalysis.CSharp
open Microsoft.CodeAnalysis.Emit
open Microsoft.CodeAnalysis.Text
open Serilog
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.FSharp.FSharpDesignTime

/// A C# project compiled for the framework MSBuild picked, under the `-r:` that names it.
[<NoComparison; NoEquality>]
type CSharpBuild =
    {
        Project: string
        Framework: string
        /// The `-r:` value MSBuild wrote for the build: what FCS reads the assembly under.
        Reference: string
        /// The C# compiler's command line, parsed once per load.
        Arguments: CSharpCommandLineArguments
        /// The C# projects it references in turn, compiled the same way.
        References: CSharpBuild list
        /// The compilation of the sources as they stood at a stamp, and the last image
        /// Roslyn could emit of them, if any.
        Emitted: Signal<(DateTime * CSharpCompilation * byte array option) option>
    }

/// Every build prepared, keyed by project and framework.
type CSharpBuilds = Signal<ImmutableDictionary<string, CSharpBuild>>

/// The live text of each C# source the editor holds open and has edited, by path.
type CSharpBuffers = Signal<ImmutableDictionary<string, string>>

/// Whether `path` is a C# project file.
let isCSharpProject (path: string) = NativePaths.HasExtension(path, ".csproj")

let private keyOf (project: string) (framework: string) =
    $"{NativePaths.NormalizeFullPath project}|{framework}"

/// The build of `reference`'s project for the framework MSBuild picked, when prepared.
let tryFind (builds: CSharpBuilds) (reference: ResolvedReference) =
    match builds.Value.TryGetValue(keyOf reference.Project reference.Framework) with
    | true, build -> Some build
    | _ -> None

/// Release cached Roslyn compilations and emitted metadata images on memory trim;
/// the next check lazily re-emits any build it needs (#713).
let internal clearEmitted (builds: CSharpBuilds) =
    for build in builds.Value.Values do
        build.Emitted.Value <- None

let private lastWrite (path: string) =
    if File.Exists path then File.GetLastWriteTimeUtc path else DateTime.MinValue

/// When the build's inputs last changed: its project file, its sources and the builds it
/// references. FCS reads the assembly again when this moves.
let rec stampOf (build: CSharpBuild) : DateTime =
    build.Project :: [ for source in build.Arguments.SourceFiles -> source.Path ]
    |> List.map lastWrite
    |> List.append (build.References |> List.map stampOf)
    |> List.max

/// A metadata-only image: the declarations FCS needs, however many method bodies fail.
let private emitOptions () =
    EmitOptions(metadataOnly = true, tolerateErrors = true, includePrivateMembers = false)

/// The syntax tree of each source the command line names and the disk has.
let private syntaxTrees (arguments: CSharpCommandLineArguments) =
    arguments.SourceFiles
    |> Seq.map _.Path
    |> Seq.filter File.Exists
    |> Seq.map (fun path ->
        use stream = File.OpenRead path
        CSharpSyntaxTree.ParseText(SourceText.From(stream, arguments.Encoding), arguments.ParseOptions, path))
    |> List.ofSeq

/// The first errors of `diagnostics`, on one line.
let private errorsOf (diagnostics: Diagnostic seq) =
    diagnostics
    |> Seq.filter (fun diagnostic -> diagnostic.Severity = DiagnosticSeverity.Error)
    |> Seq.truncate 3
    |> Seq.map string
    |> fun errors -> String.Join(' ', errors)

/// The metadata-only image of `compilation`, or why Roslyn could not emit one.
let private emit (compilation: CSharpCompilation) =
    use stream = new MemoryStream()
    let result = compilation.Emit(stream, options = emitOptions ())

    if result.Success then
        Ok(stream.ToArray())
    else
        Error(errorsOf result.Diagnostics)

/// The signing key a `/keyfile:` names is looked for beside the project.
let private strongNaming (build: CSharpBuild) =
    DesktopStrongNameProvider(ImmutableArray.Create(NativePaths.DirectoryOf build.Project))

/// Loads a source generator from the assembly a command line's `/analyzer:` names.
type private GeneratorLoader() =
    interface IAnalyzerAssemblyLoader with
        member _.AddDependencyLocation(_: string) = ()
        member _.LoadFromPath(path: string) = Reflection.Assembly.LoadFrom path

let private generatorLoader = GeneratorLoader()

/// The C# source generators `reference` holds; none when its assembly does not load here,
/// and the log says why, so a generator never costs the project its load.
let private generatorsIn (reference: Diagnostics.AnalyzerReference) =
    try
        reference.GetGenerators(LanguageNames.CSharp) |> List.ofSeq
    with error ->
        Log.Warning("Source generators of {Path} are skipped: {Reason}", reference.FullPath, error.Message)
        []

/// The C# source generators the command line's `/analyzer:` assemblies hold.
let private generatorsOf (arguments: CSharpCommandLineArguments) =
    arguments.ResolveAnalyzerReferences(generatorLoader) |> Seq.collect generatorsIn |> List.ofSeq

/// `compilation` with the sources its source generators add, as the build runs them. A
/// project that polyfills .NET Framework through one (PolySharp writes `IsExternalInit`
/// for an `init` accessor) has no image without them, and F# would read a DLL nobody built.
let private generated (arguments: CSharpCommandLineArguments) (compilation: CSharpCompilation) =
    match generatorsOf arguments with
    | [] -> compilation
    | generators ->
        CSharpGeneratorDriver.Create(generators, parseOptions = arguments.ParseOptions).RunGenerators(compilation).GetRunResult().GeneratedTrees
        |> compilation.AddSyntaxTrees

/// Each reference on the command line: a C# project compiled here is read from its
/// compilation, a file the disk has from that file, and a file it lacks — an unbuilt
/// project no build here covers — is left for the compiler to report.
let rec private metadataReferences (build: CSharpBuild) : MetadataReference list =
    let paths = NativePaths.Comparer

    build.Arguments.MetadataReferences
    |> Seq.choose (fun (reference: CommandLineReference) ->
        match build.References |> List.tryFind (fun inner -> paths.AreEqual(inner.Reference, reference.Reference)) with
        | Some inner ->
            let properties = reference.Properties
            Some((compilationOf inner).ToMetadataReference(properties.Aliases, properties.EmbedInteropTypes) :> MetadataReference)
        | None when File.Exists reference.Reference ->
            Some(MetadataReference.CreateFromFile(reference.Reference, reference.Properties) :> MetadataReference)
        | None -> None)
    |> List.ofSeq

/// Roslyn's compilation of the command line's sources against its references.
and private compile (build: CSharpBuild) =
    let name =
        build.Arguments.CompilationName
        |> Option.ofObj
        |> Option.defaultValue (NativePaths.StemOf build.Project)

    let options = build.Arguments.CompilationOptions.WithStrongNameProvider(strongNaming build)
    CSharpCompilation.Create(name, syntaxTrees build.Arguments, metadataReferences build, options)
    |> generated build.Arguments

/// `build` compiled at `stamp`, with the image Roslyn emits of it, else the `last` image it had.
and private emittedAt (build: CSharpBuild) stamp last =
    let compilation = compile build

    match emit compilation with
    | Ok image -> stamp, compilation, Some image
    | Error reason ->
        let kept = if Option.isSome last then "its last image" else "its DLL"
        Log.Warning("C# project {Path} does not emit, so F# reads {Kept}: {Reason}", build.Project, kept, reason)
        stamp, compilation, last

/// The compilation of `build` as its inputs stand now, and its image: compiled again when
/// they changed. The change is one step, so concurrent readers of a build compile it once.
and private emitted (build: CSharpBuild) =
    let refresh held =
        let stamp = stampOf build

        match held with
        | Some(at, _, _) when at = stamp -> held
        | _ -> Some(emittedAt build stamp (held |> Option.bind (fun (_, _, image) -> image)))

    build.Emitted.Update refresh |> Option.get |> fun (_, compilation, image) -> compilation, image

/// The compilation of `build` as its inputs stand now, whether or not it emits.
and private compilationOf (build: CSharpBuild) : CSharpCompilation = fst (emitted build)

/// The build's image now, as the stream FCS reads a PE from.
let private imageStream (build: CSharpBuild) : Stream option =
    snd (emitted build) |> Option.map (fun image -> new MemoryStream(image, false))

/// Whether `build` has an image for FCS. One it already holds answers without touching the
/// disk; one that did not emit is asked again, so a repaired source is read in memory at once.
let private hasImage (build: CSharpBuild) =
    match build.Emitted.Value with
    | Some(_, _, Some _) -> true
    | _ -> (snd (emitted build)).IsSome

/// FCS's reference to the build, once it has an image: read under the `-r:` MSBuild wrote,
/// through the reader FCS gives in-memory assemblies. The reader keeps the first image it opens, so this is
/// made again on every wiring; FCS keeps the builder while the stamp stands and reads the
/// new reference — the image as it stands then — once the stamp moves.
let referencedProject (build: CSharpBuild) =
    if hasImage build then
        Some(FSharpReferencedProject.PEReference((fun () -> stampOf build), DelayedILModuleReader(build.Reference, (fun _ -> imageStream build))))
    else
        None

/// The build of `reference` from `args`, compiled once and kept in `builds`. One that does
/// not emit is kept too: its source is where definition lands. [DEFINITION-CROSSLANG]
let private kept (builds: CSharpBuilds) (reference: ResolvedReference) (args: string array) references =
    let arguments = CSharpCommandLineParser.Default.Parse(args, NativePaths.DirectoryOf reference.Project, null)

    let build =
        { Project = reference.Project
          Framework = reference.Framework
          Reference = reference.Assembly
          Arguments = arguments
          References = references
          Emitted = Signal None }

    emitted build |> ignore
    builds.Set(keyOf reference.Project reference.Framework, build)
    build

/// The build of `reference`'s project for the framework MSBuild picked, compiled once and
/// kept in `builds`, the C# projects it references first; or why it could not be. A
/// project on `trail` is already being prepared: a cycle, which MSBuild refuses anyway.
let rec prepare (builds: CSharpBuilds) (trail: string list) (reference: ResolvedReference) (ct: CancellationToken) : Task<Result<CSharpBuild, string>> =
    task {
        match tryFind builds reference with
        | Some build -> return Ok build
        | None when trail |> List.exists (fun seen -> NativePaths.AreEqual(seen, reference.Project)) ->
            return Error $"{reference.Project} is referenced in a cycle"
        | None ->
            match! compilerArgs "CscCommandLineArgs" reference.Project reference.Framework ct with
            | Error reason -> return Error reason
            | Ok(args, resolved) ->
                let! references = prepareReferenced builds (reference.Project :: trail) resolved ct
                return Ok(kept builds reference args references)
    }

/// The builds of the C# projects among `resolved` that could be prepared; one that could
/// not is left for the compiler to read from its DLL, and the log says why.
and private prepareReferenced builds trail (resolved: ResolvedReference list) ct : Task<CSharpBuild list> =
    task {
        let prepared = ResizeArray<CSharpBuild>()

        for inner in resolved |> List.filter (fun inner -> isCSharpProject inner.Project) do
            match! prepare builds trail inner ct with
            | Ok build -> prepared.Add build
            | Error reason -> Log.Warning("C# project {Path} is read from its DLL: {Reason}", inner.Project, reason)

        return List.ofSeq prepared
    }

/// The documentation id of `symbol`, which names the same declaration in Roslyn.
let private docId (symbol: FSharpSymbol) =
    match symbol with
    | :? FSharpEntity as entity -> Some entity.XmlDocSig
    | :? FSharpMemberOrFunctionOrValue as value -> Some value.XmlDocSig
    | :? FSharpField as field -> Some field.XmlDocSig
    | :? FSharpUnionCase as case -> Some case.XmlDocSig
    | _ -> None

/// The build FCS read `symbol` from, when a C# project compiled here declares it.
let private buildOf (builds: CSharpBuilds) (symbol: FSharpSymbol) =
    let paths = NativePaths.Comparer

    symbol.Assembly.FileName
    |> Option.bind (fun file -> builds.Value.Values |> Seq.tryFind (fun build -> paths.AreEqual(build.Reference, file)))

/// Whether a C# project of the workspace, compiled here, declares `symbol`.
let declares (builds: CSharpBuilds) (symbol: FSharpSymbol) = (buildOf builds symbol).IsSome

let private positionsOf (location: Location) =
    let span = location.GetLineSpan()
    span.Path, span.StartLinePosition.Line, span.StartLinePosition.Character, span.EndLinePosition.Line, span.EndLinePosition.Character

/// `compilation` reading each source the editor holds unsaved from its live buffer.
let private withBuffers (buffers: CSharpBuffers) (compilation: CSharpCompilation) =
    compilation.SyntaxTrees
    |> Seq.fold (fun (current: CSharpCompilation) tree ->
        match buffers.Value.TryGetValue tree.FilePath with
        | true, text -> current.ReplaceSyntaxTree(tree, CSharpSyntaxTree.ParseText(text, downcast tree.Options, tree.FilePath))
        | _ -> current) compilation

/// The source position of the declaration `id` names in `compilation`.
let private locateIn (compilation: CSharpCompilation) (id: string) =
    DocumentationCommentId.GetFirstSymbolForDeclarationId(id, compilation)
    |> Option.ofObj
    |> Option.bind (fun declared -> declared.Locations |> Seq.tryFind _.IsInSource)
    |> Option.map positionsOf

/// Where `symbol` is declared in C# source, as the editor shows it now: its file and 0-based
/// start and end positions, found by the documentation id both compilers give one
/// declaration, in the compilation FCS read it from with the unsaved buffers on top. A
/// declaration an unsaved edit removed answers from the saved file. [DEFINITION-CROSSLANG]
let tryLocate (builds: CSharpBuilds) (buffers: CSharpBuffers) (symbol: FSharpSymbol) : (string * int * int * int * int) option =
    try
        buildOf builds symbol
        |> Option.bind (fun build -> docId symbol |> Option.map (fun id -> compilationOf build, id))
        |> Option.bind (fun (compilation, id) ->
            locateIn (withBuffers buffers compilation) id
            |> Option.orElseWith (fun () -> locateIn compilation id))
    with ex ->
        Log.Debug(ex, "[F# Definition] the C# declaration of {Symbol} was not located", symbol.DisplayName)
        None
