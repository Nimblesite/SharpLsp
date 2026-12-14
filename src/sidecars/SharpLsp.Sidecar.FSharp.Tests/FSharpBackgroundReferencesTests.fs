/// Project-wide background queries (code lens, references, incoming calls) answer
/// in-memory readers from their last check without re-checking every reader after an
/// unsaved edit in the declaring project, while reflecting a reader's own edits and
/// keeping rename exact (GitHub #314).
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES].
module SharpLsp.Sidecar.FSharp.Tests.FSharpBackgroundReferencesTests

open System
open System.Collections.Generic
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

[<Fact>]
let ``unsaved edit in declaring project does not re-check readers on code lens, references, or incoming calls`` () =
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

            // 2. Body-only unsaved edit in Core: code lens & references stay accurate without re-checking App or Extra.
            FSharpWorkspace.applyDidChange state core (coreSource "area" "side * side + 0.0")
            let! editedLenses = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "2 references", titleAt 2 editedLenses)
            Assert.Equal(Some "1 reference", titleAt 4 editedLenses)
            let afterLens = drain ()
            Assert.True(checkedNow core afterLens, $"Core checked incrementally: {afterLens}")
            Assert.False(checkedNow app afterLens, $"App must not re-check after Core edit: {afterLens}")
            Assert.False(checkedNow extra afterLens, $"Extra must not re-check after Core edit: {afterLens}")

            let! refs = FSharpReferences.getReferences state core 2 5 true CancellationToken.None
            Assert.Equal<int list>([ 2 ], linesIn core refs)
            Assert.Equal<int list>([ 4; 5 ], linesIn app refs)
            let afterRefs = drain ()
            Assert.False(checkedNow app afterRefs, $"references must not re-check App: {afterRefs}")
            Assert.False(checkedNow extra afterRefs, $"references must not re-check Extra: {afterRefs}")

            let! incoming = FSharpHierarchy.incomingCallsWithSites state core 2 5 CancellationToken.None
            Assert.Equal<string list>([ "first"; "second" ], incoming |> List.map (fun c -> c.Item.Name) |> List.sort)
            Assert.False(checkedNow extra (drain ()), "incomingCalls must not re-check non-calling reader Extra")

            // 3. A reader's own unsaved edit IS reflected immediately, without re-checking sibling readers.
            FSharpWorkspace.applyDidChange state app (appSource "let third () = area 9.0")
            let! appEditedLenses = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "3 references", titleAt 2 appEditedLenses)
            let! appEditedRefs = FSharpReferences.getReferences state core 2 5 false CancellationToken.None
            Assert.Equal<int list>([ 4; 5; 6 ], linesIn app appEditedRefs)
            let afterAppEdit = drain ()
            Assert.True(checkedNow app afterAppEdit, $"App's own edit must refresh App: {afterAppEdit}")
            Assert.False(checkedNow extra afterAppEdit, $"sibling reader Extra must not re-check: {afterAppEdit}")

            // 4. Identity-changing edit in Core skips reader re-check, and rename stays exact across all readers.
            FSharpWorkspace.applyDidChange state core (coreSource "squareArea" "side * side")
            let! renamedLenses = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "0 references", titleAt 2 renamedLenses)
            Assert.False(checkedNow app (drain ()), "identity edit in Core still skips reader re-check on code lens")

            FSharpWorkspace.applyDidChange state core (coreSource "area" "side * side")
            let! rename = FSharpRename.renameResult state core 2 5 "rectArea" CancellationToken.None
            match rename with
            | Ok edits ->
                let appEdits = edits |> List.filter (fun e -> NativePaths.AreEqual(e.FilePath, app)) |> List.map _.StartLine |> List.sort
                Assert.Equal<int list>([ 4; 5; 6 ], appEdits)
                Assert.Contains(edits, fun e -> NativePaths.AreEqual(e.FilePath, core) && e.StartLine = 2)
            | Error reason -> failwith $"exact rename must succeed: {reason}"

            // 5. After reader refreshes (via checkFile), background counts match the refreshed state.
            let! _ = FSharpWorkspace.checkFile state app
            let! converged = FSharpCodeLens.getCodeLenses state core
            Assert.Equal(Some "3 references", titleAt 2 converged)
            Assert.Equal(Some "1 reference", titleAt 4 converged)
        finally
            cleanup root
    }
