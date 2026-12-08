/// An edit invalidates only the builds the checker has built: one never checked reads the
/// live buffer when first built, so building it on the edit only blocked the request pump
/// (GitHub #678). Every check still answers from the newest buffer. [HOVER-FSHARP-OVERLAY]
module SharpLsp.Sidecar.FSharp.Tests.FSharpInvalidationTests

open System.IO
open Xunit
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.SidecarEndToEndTests
open SharpLsp.Sidecar.Common

/// The hover of the identifier on the last line of `text`, as the editor asks for it.
let private hoverLast (workspace: FSharpWorkspace.FSharpWorkspaceState) source (text: string) (name: string) =
    let lines = text.Replace("\r\n", "\n").Split('\n')
    let line = lines |> Array.findIndexBack (fun item -> item.Contains(name: string))
    FSharpWorkspace.getHover workspace source line (lines[line].IndexOf(name: string) + 2)

let private hoverText hover =
    match hover with
    | Some(markdown: string, _, _, _, _) -> markdown
    | None -> ""

[<Fact>]
let ``an edit builds no unchecked build and every check reads the newest buffer`` () =
    task {
        let dir = createTestProject ()
        try
            let workspace = FSharpWorkspace.create ()
            let! loaded = FSharpWorkspaceLoading.loadProject workspace dir
            Assert.True(Result.isOk loaded)
            let source = NativePaths.Resolve(dir, "Library.fs")
            let options = FSharpWorkspace.optionsFor workspace source |> Option.get
            let held () = FSharpWorkspaceRuntime.holdsBuilder workspace.Checker options
            Assert.Equal(Some false, held ())

            // 1. An edit before any check leaves the build unbuilt.
            let original = File.ReadAllText source
            let first = original + "\nlet editedBeforeCheck = 41\n"
            FSharpWorkspace.applyDidChange workspace source first
            Assert.Equal(Some false, held ())

            // 2. The first check builds it from the live buffer.
            let! beforeCheck = hoverLast workspace source first "editedBeforeCheck"
            Assert.Contains("editedBeforeCheck", hoverText beforeCheck)
            Assert.Contains("int", hoverText beforeCheck)
            Assert.Equal(Some true, held ())

            // 3. An edit of a built build still invalidates it: the next check sees it.
            let second = original + "\nlet editedAfterCheck = \"forty-two\"\n"
            FSharpWorkspace.applyDidChange workspace source second
            let! afterCheck = hoverLast workspace source second "editedAfterCheck"
            Assert.Contains("editedAfterCheck", hoverText afterCheck)
            Assert.Contains("string", hoverText afterCheck)
            let! gone = hoverLast workspace source first "editedBeforeCheck"
            Assert.DoesNotContain("editedBeforeCheck", hoverText gone)

            // 4. Closing the buffer hands the built build back to disk.
            FSharpWorkspace.removeOverlay workspace source
            let! onDisk = hoverLast workspace source second "editedAfterCheck"
            Assert.DoesNotContain("editedAfterCheck", hoverText onDisk)
            Assert.Equal(Some true, held ())
        finally
            try Directory.Delete(dir, true) with _ -> ()
    }

/// A sidecar keeps one checker's project cache across opens, so check the
/// old builder directly as well as the new workspace's hover. [SIDECAR-PROCESS-MEMORY]
[<Fact>]
let ``replacing a nonempty workspace retires its built graph`` () =
    task {
        let older = createTestProject ()
        let latest = createTestProject ()
        try
            let workspace = FSharpWorkspace.create ()
            let oldSource = NativePaths.Resolve(older, "Library.fs")
            let newSource = NativePaths.Resolve(latest, "Library.fs")
            let oldText = "module Library\nlet oldValue = 12\nlet observed = oldValue\n"
            let newText = "module Library\nlet newValue = \"latest\"\nlet observed = newValue\n"
            File.WriteAllText(oldSource, oldText)
            File.WriteAllText(newSource, newText)

            let! oldLoad = FSharpWorkspaceLoading.loadProject workspace older
            Assert.True(Result.isOk oldLoad)
            let! oldHover = hoverLast workspace oldSource oldText "oldValue"
            Assert.Contains("int", hoverText oldHover)
            let oldOptions = FSharpWorkspace.optionsFor workspace oldSource |> Option.get
            let stillBuilt () = FSharpWorkspaceRuntime.holdsBuilder workspace.Checker oldOptions
            Assert.Equal(Some true, stillBuilt ())

            let! newLoad = FSharpWorkspaceLoading.loadProject workspace latest
            Assert.True(Result.isOk newLoad)
            Assert.Equal(Some false, stillBuilt ())
            let! newHover = hoverLast workspace newSource newText "newValue"
            Assert.Contains("newValue", hoverText newHover)
            Assert.Contains("string", hoverText newHover)
            Assert.Equal(Some false, stillBuilt ())
        finally
            for root in [ older; latest ] do
                try Directory.Delete(root, true) with _ -> ()
    }
