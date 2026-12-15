/// Runtime plumbing for overlay-aware FSharp.Compiler.Service checks.
module SharpLsp.Sidecar.FSharp.FSharpWorkspaceRuntime

open System
open System.Collections.Immutable
open System.IO
open System.Reflection
open System.Runtime.InteropServices
open System.Security.Cryptography
open System.Threading
open System.Threading.Tasks
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Text
open SharpLsp.Sidecar.Common

/// The overlay text of `filePath`, else its text on disk. Overlays are keyed by the one
/// normal spelling of a path ([SHARPLSP-ARCHITECTURE-PATHS]).
let tryReadSource (overlays: Signal<ImmutableDictionary<string, string>>) (filePath: string) : string option =
    let normalizedPath = NativePaths.NormalizeFullPath filePath

    match overlays.Value.TryGetValue normalizedPath with
    | true, text -> Some text
    | _ when File.Exists normalizedPath -> Some(File.ReadAllText normalizedPath)
    | _ -> None

/// [DIAG-ANALYSIS-CANCELLATION]: abandon obsolete I/O before starting compiler work.
let tryReadSourceAsync overlays filePath (ct: CancellationToken) =
    Task.Run<string option>((fun () -> tryReadSource overlays filePath), ct).WaitAsync(ct)

/// A digest of `text`, so the compiler's last read of each file is known without
/// holding every source twice.
let private fingerprint (text: string) =
    Convert.ToHexString(SHA256.HashData(MemoryMarshal.AsBytes(text.AsSpan())))

/// Record what the compiler read as `filePath`'s source: its text's digest, or the
/// empty string, which no digest equals, when it found none.
let recordRead (reads: Signal<ImmutableDictionary<string, string>>) (filePath: string) (source: string option) =
    reads.Set(filePath, source |> Option.map fingerprint |> Option.defaultValue String.Empty)

/// Whether `text` is what the compiler last read as `filePath`'s source; a buffer
/// carrying it changes nothing the compiler must check again. [HOVER-FSHARP-OVERLAY]
let alreadyRead (reads: Signal<ImmutableDictionary<string, string>>) filePath text =
    match reads.Value.TryGetValue filePath with
    | true, seen -> seen = fingerprint text
    | _ -> false

/// The spelling `options` compile `filePath` under, when they compile it.
let tryProjectSourcePath (options: FSharpProjectOptions) (filePath: string) : string option =
    options.SourceFiles |> Array.tryFind (fun sourceFile -> NativePaths.AreEqual(sourceFile, filePath))

let projectSourcePath (options: FSharpProjectOptions) (filePath: string) : string =
    tryProjectSourcePath options filePath
    |> Option.defaultValue (NativePaths.NormalizeFullPath filePath)

let private requiredFcs (message: string) (value: 'T | null) : 'T =
    match value with
    | null -> invalidOp message
    | value -> value

let private publicStatic = BindingFlags.Public ||| BindingFlags.Static

let private documentSourceType () =
    typeof<FSharpChecker>.Assembly.GetType("FSharp.Compiler.CodeAnalysis.DocumentSource", true)
    |> requiredFcs "FCS DocumentSource type was not found."

let private isCustomFactory
    (sourceType: Type)
    (readDocument: string -> Async<ISourceText option>)
    (methodInfo: MethodInfo)
    =
    let parameters = methodInfo.GetParameters()

    methodInfo.Name = "NewCustom"
    && methodInfo.ReturnType = sourceType
    && parameters.Length = 1
    && parameters[0].ParameterType.IsAssignableFrom(readDocument.GetType())

let private customFactory (sourceType: Type) (readDocument: string -> Async<ISourceText option>) =
    sourceType.GetMethods(publicStatic)
    |> Array.tryFind (isCustomFactory sourceType readDocument)
    |> Option.defaultWith (fun () -> invalidOp "FCS DocumentSource.Custom factory was not found.")

let private createDocumentSource sourceType (readDocument: string -> Async<ISourceText option>) =
    customFactory sourceType readDocument
    |> fun factory -> factory.Invoke(null, [| box readDocument |])
    |> requiredFcs "FCS DocumentSource.Custom returned null."

let private isSomeFactory (sourceType: Type) (optionType: Type) (methodInfo: MethodInfo) =
    let parameters = methodInfo.GetParameters()

    methodInfo.Name = "Some"
    && methodInfo.ReturnType = optionType
    && parameters.Length = 1
    && parameters[0].ParameterType = sourceType

let private wrapDocumentSource (sourceType: Type) (documentSource: obj) =
    let optionType = typedefof<option<_>>.MakeGenericType sourceType

    let factory =
        optionType.GetMethods(publicStatic)
        |> Array.tryFind (isSomeFactory sourceType optionType)
        |> Option.defaultWith (fun () -> invalidOp "FCS DocumentSource option factory was not found.")

    let value =
        factory.Invoke(null, [| documentSource |])
        |> requiredFcs "FCS DocumentSource option factory returned null."

    optionType, value

let private hasNamedParameter name parameterType (parameters: ParameterInfo array) =
    parameters
    |> Array.exists (fun parameter -> parameter.Name = name && parameter.ParameterType = parameterType)

let private isCheckerFactory (documentSourceOptionType: Type) (methodInfo: MethodInfo) =
    let parameters = methodInfo.GetParameters()

    methodInfo.Name = "Create"
    && methodInfo.ReturnType = typeof<FSharpChecker>
    && parameters.Length = 14
    && hasNamedParameter "projectCacheSize" typeof<int option> parameters
    && hasNamedParameter "keepAssemblyContents" typeof<bool option> parameters
    && hasNamedParameter "documentSource" documentSourceOptionType parameters

/// How many project builders the checker keeps. FCS's default of three suits an editor
/// checking one project at a time; a project-wide query here checks the declaring project
/// and every project that reads it, and a builder evicted during one query is rebuilt from
/// scratch by the next. FsAutoComplete keeps 200 as well.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let private projectCacheSize = 200

let private checkerFactory (documentSourceOptionType: Type) =
    typeof<FSharpChecker>.GetMethods(publicStatic)
    |> Array.tryFind (isCheckerFactory documentSourceOptionType)
    |> Option.defaultWith (fun () -> invalidOp "Overlay-aware FSharpChecker.Create overload was not found.")

let private setArgument (parameters: ParameterInfo array) (arguments: objnull array) name value =
    let index =
        parameters
        |> Array.tryFindIndex (fun parameter -> parameter.Name = name)
        |> Option.defaultWith (fun () -> invalidOp $"FSharpChecker.Create parameter '{name}' was not found.")

    arguments[index] <- value

let private checkerArguments (factory: MethodInfo) (documentSourceOption: obj) =
    let parameters = factory.GetParameters()
    let arguments = Array.zeroCreate<objnull> parameters.Length
    setArgument parameters arguments "projectCacheSize" (box (Some projectCacheSize))
    setArgument parameters arguments "keepAssemblyContents" (box (Some true))
    setArgument parameters arguments "keepAllBackgroundResolutions" (box (Some false))
    setArgument parameters arguments "enableBackgroundItemKeyStoreAndSemanticClassification" (box (Some true))
    setArgument parameters arguments "documentSource" documentSourceOption
    arguments

/// Create a checker whose project-wide reads honor in-memory editor overlays.
let createOverlayAwareChecker (readDocument: string -> Async<ISourceText option>) : FSharpChecker =
    let sourceType = documentSourceType ()
    let documentSource = createDocumentSource sourceType readDocument
    let optionType, documentSourceOption = wrapDocumentSource sourceType documentSource
    let factory = checkerFactory optionType

    factory.Invoke(null, checkerArguments factory documentSourceOption)
    |> requiredFcs "FSharpChecker.Create returned null."
    :?> FSharpChecker

let private isNotifyMethod (methodInfo: MethodInfo) =
    let parameters = methodInfo.GetParameters()

    methodInfo.Name = "NotifyFileChanged"
    && methodInfo.ReturnType = typeof<Async<unit>>
    && parameters.Length = 3
    && parameters[0].ParameterType = typeof<string>
    && parameters[1].ParameterType = typeof<FSharpProjectOptions>
    && parameters[2].ParameterType = typeof<string option>

let private notifyMethod () =
    typeof<FSharpChecker>.GetMethods(BindingFlags.Public ||| BindingFlags.Instance)
    |> Array.tryFind isNotifyMethod
    |> Option.defaultWith (fun () -> invalidOp "FSharpChecker.NotifyFileChanged was not found.")

/// Notify a custom-document-source checker without exposing experimental APIs.
let notifyFileChanged (checker: FSharpChecker) (filePath: string) (options: FSharpProjectOptions) =
    let arguments: objnull array = [| box filePath; box options; null |]

    (notifyMethod ()).Invoke(checker, arguments)
    |> requiredFcs "FSharpChecker.NotifyFileChanged returned null."
    :?> Async<unit>
    // Called only for a build the checker holds (`holdsBuilder`), so it marks the file stale
    // without building anything; its callers are synchronous notification handlers. (#678)
    // fsharplint:disable-next-line NoAsyncRunSynchronouslyInLibrary
    |> Async.RunSynchronously

let private internalMember = BindingFlags.NonPublic ||| BindingFlags.Instance

/// A non-null reflected value, or None.
let private valueOf (value: objnull) : obj option =
    match value with
    | null -> None
    | value -> Some value

/// Whether `checker` holds a built incremental builder for `options`, read without building
/// one: the checker's NotifyFileChanged first gets or BUILDS the builder (#678). None when the
/// checker's internals cannot be read.
let holdsBuilder (checker: FSharpChecker) (options: FSharpProjectOptions) : bool option =
    let field = typeof<FSharpChecker>.GetField("backgroundCompiler", internalMember)
    let compiler = field |> Option.ofObj |> Option.bind (fun field -> valueOf (field.GetValue checker))
    let lookup (compiler: obj) =
        compiler.GetType().GetMethod("tryGetBuilderNode", internalMember)
        |> Option.ofObj
        |> Option.map (fun lookup -> valueOf (lookup.Invoke(compiler, [| box options |])))
    let built (node: obj) =
        node.GetType().GetProperty("Value")
        |> Option.ofObj
        |> Option.bind (fun value -> valueOf (value.GetValue node))
        |> Option.bind (fun graph -> graph.GetType().GetProperty("HasValue", internalMember) |> Option.ofObj |> Option.map (fun has -> has.GetValue graph))
        |> Option.bind (fun has -> match has with :? bool as has -> Some has | _ -> None)
    compiler
    |> Option.bind lookup
    |> Option.bind (fun node -> match node with None -> Some false | Some node -> built node)
