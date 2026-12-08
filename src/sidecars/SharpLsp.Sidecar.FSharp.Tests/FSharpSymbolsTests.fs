/// Coverage for F# document symbols and signature help — ALL real, NO mocks.
/// Drives FSharpSymbols (parse-only navigation items) and FSharpSignature
/// (FCS GetMethods) against a real loaded workspace plus pure-helper branches.
module SharpLsp.Sidecar.FSharp.Tests.FSharpSymbolsTests

open System.IO
open Xunit
open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Text
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.SidecarEndToEndTests
open SharpLsp.Sidecar.Common

// A real loaded workspace, built once from a real temp .fsproj.
let private loaded =
    lazy
        (let dir = createTestProject ()
         let ws = FSharpWorkspace.create ()
         (FSharpWorkspaceLoading.loadProject ws dir).GetAwaiter().GetResult() |> ignore
         (ws, NativePaths.Resolve(dir, "Library.fs")))

let private missing = "/sharplsp/definitely/not/a/real/file.fs"

/// Flatten a symbol tree to the set of all names (top-level + nested).
let private symbolNames (items: FSharpSymbols.SymbolItem list) : string list =
    let rec walk acc (xs: FSharpSymbols.SymbolItem list) =
        xs |> List.fold (fun a (x: FSharpSymbols.SymbolItem) -> walk (x.Name :: a) x.Children) acc
    walk [] items

// ── Document symbols ─────────────────────────────────────────────

[<Fact>]
let ``documentSymbols returns top-level types and nested members`` () =
    task {
        let (ws, src) = loaded.Value
        let! symbols = FSharpSymbols.documentSymbols ws src
        Assert.NotEmpty(symbols)
        let names = symbolNames symbols
        // Top-level declarations spanning record, function, interface and class.
        Assert.Contains("Person", names)
        Assert.Contains("add", names)
        Assert.Contains("IGreeter", names)
        Assert.Contains("SimpleGreeter", names)
        Assert.Contains("Counter", names)
        // A nested member (Counter.Value) proves children are populated.
        Assert.Contains("Value", names)
    }

/// A namespace of doc-commented declarations, the shape of the tutorial's fixture.
let private documented =
    String.concat
        "\n"
        [ "namespace Documented"
          ""
          "/// A geometric shape."
          "type Shape ="
          "    | Circle of radius: float"
          ""
          "/// Shapes and what they cover."
          "module Geometry ="
          "    /// The area of a shape."
          "    let area (Circle r) = r * r"
          "" ]

/// Every symbol in a tree, top level and nested.
[<TailCall>]
let rec private allSymbols (items: FSharpSymbols.SymbolItem list) =
    items |> List.collect (fun item -> item :: allSymbols item.Children)

/// The text a symbol's selectionRange covers in `lines`.
let private selected (lines: string[]) (item: FSharpSymbols.SymbolItem) =
    Assert.Equal(item.SelStartLine, item.SelEndLine)
    lines[item.SelStartLine].Substring(item.SelStartCharacter, item.SelEndCharacter - item.SelStartCharacter)

/// LSP 3.17: selectionRange is "the range that should be selected and revealed when
/// this symbol is being picked, e.g. the name of a function". A doc comment is not
/// the name: an editor that reveals it, or hovers there, lands on `///`. [FS-DOCSYMBOL]
[<Fact>]
let ``documentSymbols selects each declaration's name, never its doc comment`` () =
    task {
        let file = NativePaths.Temp($"sharplsp-docsym-{System.Guid.NewGuid():N}.fs")
        File.WriteAllText(file, documented)

        try
            let! symbols = FSharpSymbols.documentSymbols (FSharpWorkspace.create ()) file
            let lines = documented.Split('\n')
            let byName name = allSymbols symbols |> List.find (fun item -> item.Name = name)

            Assert.Equal("Shape", selected lines (byName "Shape"))
            Assert.Equal((3, 5), ((byName "Shape").SelStartLine, (byName "Shape").SelStartCharacter))
            Assert.Equal("Geometry", selected lines (byName "Geometry"))
            Assert.Equal("area", selected lines (byName "area"))
            // The outer range still spans the declaration, so it contains the selection.
            Assert.True((byName "Shape").StartLine <= 3 && (byName "Shape").EndLine >= 4)
        finally
            File.Delete file
    }

[<Fact>]
let ``documentSymbols on a missing file returns empty`` () =
    task {
        let (ws, _) = loaded.Value
        let! symbols = FSharpSymbols.documentSymbols ws missing
        Assert.Empty(symbols)
    }

[<Fact>]
let ``documentSymbols parses without a loaded project`` () =
    task {
        let (_, src) = loaded.Value
        // Fresh workspace: ProjectOptions = None drives the Default-parsing-options arm.
        let fresh = FSharpWorkspace.create ()
        let! symbols = FSharpSymbols.documentSymbols fresh src
        Assert.NotEmpty(symbols)
    }

/// The batched read-ahead keeps request order, answers a repeated file the same
/// and a missing one empty, and yields at once to a cancelled load. [PERF-PROGRESSIVE-LOAD]
[<Fact>]
let ``documentSymbolsOf answers every file in order and honours cancellation`` () =
    task {
        let (ws, src) = loaded.Value
        let! single = FSharpSymbols.documentSymbols ws src
        let! batch = FSharpSymbols.documentSymbolsOf ws [| src; missing; src |] System.Threading.CancellationToken.None
        Assert.Equal<string array>([| src; missing; src |], batch |> Array.map fst)
        Assert.Equal<string list>(symbolNames single, symbolNames (snd batch[0]))
        Assert.Equal<string list>(symbolNames single, symbolNames (snd batch[2]))
        Assert.Empty(snd batch[1])
        let! none = FSharpSymbols.documentSymbolsOf ws [||] System.Threading.CancellationToken.None
        Assert.Empty(none)
        use cancelled = new System.Threading.CancellationTokenSource()
        cancelled.Cancel()
        let! _ =
            Assert.ThrowsAnyAsync<System.OperationCanceledException>(fun () ->
                FSharpSymbols.documentSymbolsOf ws [| src |] cancelled.Token :> System.Threading.Tasks.Task)
        ()
    }

// ── Signature help ───────────────────────────────────────────────

[<Fact>]
let ``signatureHelp resolves a constructor call`` () =
    task {
        let (ws, src) = loaded.Value
        let lines = File.ReadAllText(src).Replace("\r\n", "\n").Split('\n')
        let lineIdx = lines |> Array.findIndex (fun l -> l.Contains "Counter(0)")
        let col = lines[lineIdx].IndexOf("Counter(") + "Counter(".Length
        let! help = FSharpSignature.signatureHelp ws src lineIdx col
        Assert.True(help.IsSome)
        Assert.NotEmpty((help.Value).Signatures)
    }

[<Fact>]
let ``signatureHelp on a missing file returns None`` () =
    task {
        let (ws, _) = loaded.Value
        let! help = FSharpSignature.signatureHelp ws missing 0 0
        Assert.True(help.IsNone)
    }

[<Fact>]
let ``signatureHelp outside any call returns None`` () =
    task {
        let (ws, src) = loaded.Value
        // Line 0 col 0 is the `module` header — no enclosing call.
        let! help = FSharpSignature.signatureHelp ws src 0 0
        Assert.True(help.IsNone)
    }

// ── nameBeforeParen (compiler syntax parsing) ─────────────────────

let private parsedCallName text caret =
    let state = FSharpWorkspace.create ()
    let path = "SignatureCall.fsx"
    let options = { FSharpParsingOptions.Default with SourceFiles = [| path |] }
    // A parse of one in-memory line for a synchronous theory helper.
    // fsharplint:disable-next-line NoAsyncRunSynchronouslyInLibrary
    let parsed = state.Checker.ParseFile(path, SourceText.ofString text, options) |> Async.RunSynchronously
    FSharpSignature.nameBeforeParen parsed (Position.mkPos 1 caret)
    |> Option.map (fun (ending, names) -> ending.Column, names)

[<Fact>]
let ``nameBeforeParen extracts simple and qualified names`` () =
    Assert.Equal(Some(7, [ "Counter" ]), parsedCallName "Counter(0)" 8)
    Assert.Equal(Some(7, [ "Counter" ]), parsedCallName "Counter()" 8)
    Assert.Equal(Some(10, [ "A"; "B"; "create" ]), parsedCallName "A.B.create(1)" 11)
    Assert.Equal(Some(10, [ "A"; "B"; "create" ]), parsedCallName "A.B.create (1)" 12)

[<Fact>]
let ``nameBeforeParen returns None without a usable call`` () =
    Assert.Equal(None, parsedCallName "no parens" 5)
    Assert.Equal(None, parsedCallName "" 0)
    Assert.Equal(None, parsedCallName "()" 1)
    Assert.Equal(None, parsedCallName "Counter(0)" 10)

[<Fact>]
let ``nameBeforeParen skips balanced inner parens`` () =
    // Caret after the comma must resolve the OUTER call `f`, skipping `g(x)`.
    match parsedCallName "f(g(x), y)" 8 with
    | Some(_, names) -> Assert.Equal<string list>([ "f" ], names)
    | None -> Assert.Fail("expected the outer call name")
