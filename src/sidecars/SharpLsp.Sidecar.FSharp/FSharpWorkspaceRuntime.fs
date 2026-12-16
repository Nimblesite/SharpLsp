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

/// The spelling `options` compile `filePath` under, when they compile it. Every request asks,
/// so the root's `paths` answer: they remember each source between requests.
let tryProjectSourcePath (paths: PathIdentity) (options: FSharpProjectOptions) (filePath: string) : string option =
    options.SourceFiles |> Array.tryFind (fun sourceFile -> paths.AreEqual(sourceFile, filePath))

let projectSourcePath (paths: PathIdentity) (options: FSharpProjectOptions) (filePath: string) : string =
    tryProjectSourcePath paths options filePath
    |> Option.defaultValue (NativePaths.NormalizeFullPath filePath)

/// How many project builders the checker keeps. FCS's default of three suits an editor
/// checking one project at a time; a project-wide query here checks the declaring project
/// and every project that reads it, and a builder evicted during one query is rebuilt from
/// scratch by the next. FsAutoComplete keeps 200 as well.
/// [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]
let private projectCacheSize = 200

// FCS marks document sources and NotifyFileChanged experimental (FS0057). Calling them
// directly makes a change to their shape a build error, where reflection made it a crash.
#nowarn "57"

/// Create a checker whose project-wide reads honor in-memory editor overlays.
let createOverlayAwareChecker (readDocument: string -> Async<ISourceText option>) : FSharpChecker =
    FSharpChecker.Create(
        projectCacheSize = projectCacheSize,
        keepAssemblyContents = true,
        keepAllBackgroundResolutions = false,
        enableBackgroundItemKeyStoreAndSemanticClassification = true,
        documentSource = DocumentSource.Custom readDocument
    )

/// Mark `filePath` stale in a checker that reads its sources from the overlays.
let notifyFileChanged (checker: FSharpChecker) (filePath: string) (options: FSharpProjectOptions) =
    checker.NotifyFileChanged(filePath, options)
    // Called only for a build the checker holds (`holdsBuilder`), so it marks the file stale
    // without building anything; its callers are synchronous notification handlers. (#678)
    // fsharplint:disable-next-line NoAsyncRunSynchronouslyInLibrary
    |> Async.RunSynchronously

#warnon "57"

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
