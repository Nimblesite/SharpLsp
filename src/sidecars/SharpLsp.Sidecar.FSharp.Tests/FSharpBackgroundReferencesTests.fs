/// One symbol's project-wide queries (references, incoming calls) answer in-memory
/// readers from their last check without re-checking every reader after an unsaved edit
/// in the declaring project, while reflecting a reader's own edits. A lens, which counts
/// every definition of a file, and rename stay on the exact whole-project checks
/// (GitHub #314).
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES].
module SharpLsp.Sidecar.FSharp.Tests.FSharpBackgroundReferencesTests

open System
open System.Collections.Concurrent
open System.Collections.Generic
open System.Diagnostics
open System.Threading
open Xunit
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.FSharpCoverageTests

let private coreSource (name: string) (body: string) =
    String.Join(
        "\n",
        [ "module Core.Shapes"
          ""
          $"let {name} (side: float) = {body}"
          ""
          "let perimeter (side: float) = 4.0 * side"
          "" ]
    )

let private appSource (extraCall: string) =
    String.Join(
        "\n",
        [ "module App.Main"
          ""
          "open Core.Shapes"
          ""
          "let first () = area 2.0"
          "let second () = area 5.0"
          extraCall
          "" ]
    )

let private extraSource =
    String.Join(
        "\n",
        [ "module Extra.Main"
          ""
          "open Core.Shapes"
          ""
          "let edge = perimeter 3.0"
          "" ]
    )

let private openThreeProjectSolution () =
    task {
        let root = NativePaths.Temp($"sharplsp-bg-refs-{Guid.NewGuid():N}")
        let toCore = [ NativePaths.Join("..", "Core", "Core.fsproj") ]
        let core = FSharpMultiProjectTests.writeProject root "Core" "Shapes.fs" (coreSource "area" "side * side") []
        let app = FSharpMultiProjectTests.writeProject root "App" "Main.fs" (appSource "") toCore
        let extra = FSharpMultiProjectTests.writeProject root "Extra" "Main.fs" extraSource toCore
        let state = FSharpWorkspace.create ()
        let! loaded = FSharpWorkspaceLoading.loadProject state root
        Assert.True(Result.isOk loaded, $"all three projects load: {loaded}")
        return state, root, core, app, extra
    }

let private titleAt line (lenses: FSharpCodeLens.CodeLensEntry list) =
    lenses |> List.tryFind (fun lens -> lens.Line = line) |> Option.map _.Title

let private linesIn file (locations: FSharpWorkspace.DefinitionLocation list) =
    locations
    |> List.filter (fun loc -> NativePaths.AreEqual(loc.FilePath, file))
    |> List.map _.Line
    |> List.sort

let private checkedNow file (seen: string list) =
    seen |> List.exists (fun path -> NativePaths.AreEqual(path, file))

/// The compiler's own trace of every background-references query it starts on one of
/// `readers`: a query asks a reader file once. Another test's queries, on its own files,
/// are never among them.
let private readerQueries (readers: string list) =
    let asked = ConcurrentQueue<string>()

    let started (activity: Activity) =
        match activity.OperationName, activity.GetTagItem "fileName" with
        | "BackgroundCompiler.FindReferencesInFile", (:? string as file) ->
            readers |> List.filter (fun reader -> NativePaths.AreEqual(reader, file)) |> List.iter asked.Enqueue
        | _ -> ()

    let listener =
        new ActivityListener(
            ShouldListenTo = (fun source -> source.Name = "fsc"),
            Sample = (fun _ -> ActivitySamplingResult.AllData),
            ActivityStarted = started
        )

    ActivitySource.AddActivityListener listener
    listener, asked

/// The reader files asked since the last call, in order of file.
let private drained (asked: ConcurrentQueue<string>) =
    let files = asked.ToArray() |> List.ofArray |> List.sort
    asked.Clear()
    files

[<Fact>]
let ``unsaved edit in declaring project does not re-check readers on references or incoming calls, and the lens stays exact`` () =
    task {
        let! state, root, core, app, extra = openThreeProjectSolution ()
        try
            let checkedFiles = List<string>()
            use _sub = state.Checker.FileChecked.Subscribe(fun (file, _) -> lock checkedFiles (fun () -> checkedFiles.Add file))
            let drain () =
                lock checkedFiles (fun () ->
                    let seen = List.ofSeq checkedFiles
                    checkedFiles.Clear()
                    seen)

            // 1. Cold query checks declaring project and readers once.
            let! coldLenses = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "2 references", titleAt 2 coldLenses)
            Assert.Equal(Some "1 reference", titleAt 4 coldLenses)
            let coldChecked = drain ()
            Assert.True(checkedNow core coldChecked && checkedNow app coldChecked && checkedNow extra coldChecked)

            // 2. Body-only unsaved edit in Core: references & incoming calls stay accurate without re-checking App or Extra.
            FSharpWorkspace.applyDidChange state core (coreSource "area" "side * side + 0.0")
            let! refs = FSharpReferences.getReferences state core 2 5 true CancellationToken.None
            Assert.Equal<int list>([ 2 ], linesIn core refs)
            Assert.Equal<int list>([ 4; 5 ], linesIn app refs)
            let afterRefs = drain ()
            Assert.True(checkedNow core afterRefs, $"Core checked incrementally: {afterRefs}")
            Assert.False(checkedNow app afterRefs, $"references must not re-check App: {afterRefs}")
            Assert.False(checkedNow extra afterRefs, $"references must not re-check Extra: {afterRefs}")

            let! incoming = FSharpHierarchy.incomingCallsWithSites state core 2 5 CancellationToken.None
            Assert.Equal<string list>([ "first"; "second" ], incoming |> List.map (fun c -> c.Item.Name) |> List.sort)
            Assert.False(checkedNow extra (drain ()), "incomingCalls must not re-check non-calling reader Extra")

            // The lens counts from the whole-project checks, so it is exact after the edit and brings Extra up to date.
            let! editedLenses = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "2 references", titleAt 2 editedLenses)
            Assert.Equal(Some "1 reference", titleAt 4 editedLenses)
            Assert.True(checkedNow extra (drain ()), "the lens checks every reader the edit made stale")

            // 3. A reader's own unsaved edit IS reflected immediately, without re-checking sibling readers.
            FSharpWorkspace.applyDidChange state app (appSource "let third () = area 9.0")
            let! appEditedLenses = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "3 references", titleAt 2 appEditedLenses)
            let! appEditedRefs = FSharpReferences.getReferences state core 2 5 false CancellationToken.None
            Assert.Equal<int list>([ 4; 5; 6 ], linesIn app appEditedRefs)
            let afterAppEdit = drain ()
            Assert.True(checkedNow app afterAppEdit, $"App's own edit must refresh App: {afterAppEdit}")
            Assert.False(checkedNow extra afterAppEdit, $"sibling reader Extra must not re-check: {afterAppEdit}")

            // 4. Identity-changing edit in Core skips reader re-check on references, the lens counts the readers as they
            //    now compile, and rename stays exact across all readers.
            FSharpWorkspace.applyDidChange state core (coreSource "squareArea" "side * side")
            let! renamedRefs = FSharpReferences.getReferences state core 2 5 false CancellationToken.None
            Assert.Empty(renamedRefs)
            Assert.False(checkedNow app (drain ()), "identity edit in Core still skips reader re-check on references")
            let! renamedLenses = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "0 references", titleAt 2 renamedLenses)

            FSharpWorkspace.applyDidChange state core (coreSource "area" "side * side")
            let! rename = FSharpRename.renameResult state core 2 5 "rectArea" CancellationToken.None
            match rename with
            | Ok edits ->
                let appEdits = edits |> List.filter (fun e -> NativePaths.AreEqual(e.FilePath, app)) |> List.map _.StartLine |> List.sort
                Assert.Equal<int list>([ 4; 5; 6 ], appEdits)
                Assert.Contains(edits, fun e -> NativePaths.AreEqual(e.FilePath, core) && e.StartLine = 2)
            | Error reason -> failwith $"exact rename must succeed: {reason}"

            // 5. After reader refreshes (via checkFile), counts match the refreshed state.
            let! _ = FSharpWorkspace.checkFile state app
            let! converged = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "3 references", titleAt 2 converged)
            Assert.Equal(Some "1 reference", titleAt 4 converged)
        finally
            cleanup root
    }

/// A lens counts every definition of a file at once, so answering it per reader file asks
/// the compiler definitions x reader files times: 6.5 s against 0.33 s for eighty
/// definitions read by 135 files. It counts from the whole-project checks, which ask per
/// project; one symbol's references and callers ask each reader file once (GitHub #314).
[<Fact>]
let ``a lens never asks the compiler per reader file, and one symbol's references and callers ask each once`` () =
    task {
        let! state, root, core, app, extra = openThreeProjectSolution ()
        try
            let listener, asked = readerQueries [ app; extra ]
            use _listening = listener
            let readers = List.sort [ app; extra ]

            // 1. A cold lens and the next one count every definition and ask no reader file.
            for _ in 1 .. 2 do
                let! lenses = FSharpCodeLens.getCodeLenses state core
                Assert.Equal(Some "2 references", titleAt 2 lenses)
                Assert.Equal(Some "1 reference", titleAt 4 lenses)
                Assert.Equal(3, lenses.Length)
                Assert.Empty(drained asked)

            // 2. A reader's own unsaved edit is counted, still without asking per file.
            FSharpWorkspace.applyDidChange state app (appSource "let third () = area 9.0")
            let! edited = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "3 references", titleAt 2 edited)
            Assert.Equal(Some "1 reference", titleAt 4 edited)
            Assert.Empty(drained asked)

            // 3. One symbol's references ask each reader file exactly once.
            let! refs = FSharpReferences.getReferences state core 2 5 true CancellationToken.None
            Assert.Equal<int list>([ 2 ], linesIn core refs)
            Assert.Equal<int list>([ 4; 5; 6 ], linesIn app refs)
            Assert.Empty(linesIn extra refs)
            Assert.Equal<string list>(readers, drained asked)

            // 4. So do its callers, and a lens after an unsaved edit of the declaring file asks none.
            let! incoming = FSharpHierarchy.incomingCallsWithSites state core 2 5 CancellationToken.None
            Assert.Equal<string list>([ "first"; "second"; "third" ], incoming |> List.map (fun c -> c.Item.Name) |> List.sort)
            Assert.Equal<string list>(readers, drained asked)
            FSharpWorkspace.applyDidChange state core (coreSource "area" "side * side + 0.0")
            let! afterCoreEdit = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "3 references", titleAt 2 afterCoreEdit)
            Assert.Equal(Some "1 reference", titleAt 4 afterCoreEdit)
            Assert.Empty(drained asked)
        finally
            cleanup root
    }
