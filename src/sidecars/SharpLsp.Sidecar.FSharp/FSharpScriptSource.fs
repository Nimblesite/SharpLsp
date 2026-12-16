/// FCS's implicit root reads share the source already supplied to script resolution.
/// Implements [SCRIPT-FSX-OPTIONS] and [DIAG-ANALYSIS-CANCELLATION].
module internal SharpLsp.Sidecar.FSharp.FSharpScriptSource

open System
open System.IO
open System.Text
open System.Threading
open FSharp.Compiler.IO
open SharpLsp.Sidecar.Common

/// FCS reads every file through one object it holds for the process, so the file system
/// put there carries the request's own root text: never compiler results or an overlay store.
type private SnapshotFileSystem() =
    inherit DefaultFileSystem()
    let snapshot = AsyncLocal<(string * string) option>()

    /// The root path and text of the request running here.
    member _.Snapshot = snapshot

    override _.OpenFileForReadShim(filePath, ?useMemoryMappedFile, ?shouldShadowCopy) =
        match snapshot.Value with
        | Some(root, source) when NativePaths.AreEqual(root, filePath) ->
            new MemoryStream(Encoding.UTF8.GetBytes(source), false) :> Stream
        | _ ->
            base.OpenFileForReadShim(filePath, ?useMemoryMappedFile = useMemoryMappedFile,
                                    ?shouldShadowCopy = shouldShadowCopy)

/// FCS's file system, put there once however many requests arrive first: whoever replaces
/// the original holds the original's own lock.
[<TailCall>]
let rec private installed () =
    match FileSystem with
    | :? SnapshotFileSystem as ours -> ours
    | original ->
        lock original (fun () ->
            if Object.ReferenceEquals(FileSystem, original) then
                FileSystem <- SnapshotFileSystem())

        installed ()

/// Async execution inherits only this request's root text and restores its caller's scope.
let enter filePath source =
    let snapshot = (installed ()).Snapshot
    let previous = snapshot.Value
    snapshot.Value <- Some(filePath, source)
    { new IDisposable with member _.Dispose() = snapshot.Value <- previous }
