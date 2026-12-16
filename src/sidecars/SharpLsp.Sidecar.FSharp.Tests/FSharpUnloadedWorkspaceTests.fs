/// What the F# sidecar does BEFORE a project is loaded.
///
/// The host connects and starts forwarding editor traffic immediately, so every
/// one of these entry points is called against an empty workspace on real
/// sessions — during startup, and again after a crash-restart. Each must answer
/// "nothing yet" instead of throwing: an exception here escapes into the IPC
/// loop and takes the language features down for the rest of the session.
/// [HOVER-FSHARP-OVERLAY] / [SHARPLSP-FEATURES-NAVIGATION].
module SharpLsp.Sidecar.FSharp.Tests.FSharpUnloadedWorkspaceTests

open FSharp.Compiler.Text
open Xunit
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.FSharp.Tests.FSharpCoverageTests
open SharpLsp.Sidecar.FSharp.Tests.FSharpDeclarationKindTests
open SharpLsp.Sidecar.Common

/// An editor sends `didChange` for files the workspace has never heard of —
/// including before the project finishes cracking. The buffer must still be
/// recorded, and read back in preference to whatever is on disk.
[<Fact>]
let ``didChange before a project loads still records the live buffer`` () =
    let fresh = FSharpWorkspace.create ()
    let path = NativePaths.Temp("sharplsp-unloaded-buffer.fs")
    let text = "module Unloaded\n\nlet typedButNeverSaved = 1\n"

    FSharpWorkspace.applyDidChange fresh path text

    Assert.False(fresh.IsLoaded.Value)
    Assert.Equal(text, FSharpWorkspace.readSource fresh path)

/// With no project options there is no canonical spelling to map onto, so the
/// request path must be normalised to the same key `didChange` wrote under —
/// otherwise the overlay is written and then never found again.
[<Fact>]
let ``a request path resolves to the overlay key when no project is loaded`` () =
    let fresh = FSharpWorkspace.create ()
    let relative = NativePaths.Join(".", "Unloaded.fs")

    let resolved = FSharpWorkspace.projectFilePath fresh relative

    Assert.Equal(NativePaths.NormalizeFullPath relative, resolved)
    Assert.True(NativePaths.IsRooted(resolved), "overlay keys are absolute so one file has one key")

/// Completion, hover and diagnostics all funnel through a check. Without a
/// project there is nothing to check against, so the check must decline rather
/// than dereference the absent project options.
[<Fact>]
let ``checking a file against an unloaded workspace declines instead of throwing`` () = task {
    let fresh = FSharpWorkspace.create ()
    let path = NativePaths.Temp("sharplsp-unloaded-check.fs")

    let! withSource = FSharpWorkspace.checkFileWithSource fresh path "module Unloaded\nlet x = 1\n" System.Threading.CancellationToken.None

    Assert.True(withSource.IsNone)
}

/// Rename filters uses down to those declared inside the project. With no
/// project loaded nothing qualifies — the alternative is renaming symbols that
/// live in a NuGet package or the BCL.
[<Fact>]
let ``no symbol belongs to a workspace that has not been loaded`` () = task {
    let! (state, dir, _fsproj, paths) = kindProject ()

    try
        let! checkData = FSharpWorkspace.checkFileWithParse state paths[0]

        match checkData with
        | None -> failwith "the kind fixture must check"
        | Some(_parse, check, source) ->
            let line = kindLineOf "let sample ="
            let symbolUse = FSharpWorkspace.getSymbolUse check source line 6

            match symbolUse with
            | None -> failwith "expected a symbol use on the `sample` binding"
            | Some found ->
                // The very same symbol IS in the loaded workspace...
                Assert.True(FSharpWorkspace.isSymbolInProject state found.Symbol)
                // ...and is not in one that owns no project options.
                Assert.False(FSharpWorkspace.isSymbolInProject (FSharpWorkspace.create ()) found.Symbol)
    finally
        cleanup dir
}

/// Every request looks its file up among the project's sources. The root's path identity
/// answers, so the next look-up asks it rather than the disk about each file again: one
/// identity per comparison read every folder on the path for every file, on every request.
/// [SHARPLSP-ARCHITECTURE-PATHS] [SHARPLSP-ARCHITECTURE-STATE]
[<Fact>]
let ``looking a file up among a project's sources is remembered by the root`` () = task {
    let! (state, dir, fsproj, paths) = kindProject ()

    try
        // The project file is a source of nothing, so it is compared with every source.
        let remembers (ask: FSharpWorkspace.FSharpWorkspaceState -> unit) =
            let root = FSharpWorkspace.create ()
            root.ProjectOptions.Value <- state.ProjectOptions.Value
            for entry in state.Projects.Value do root.Projects.Set(entry.Key, entry.Value)
            Assert.False(root.Paths.Remembers paths[0], "a new root remembers nothing")
            ask root
            Assert.True(root.Paths.Remembers paths[0], "the source is remembered")
            Assert.True(root.Paths.Remembers fsproj, "and so is the file asked about")

        remembers (fun root -> Assert.True((FSharpWorkspace.projectOf root fsproj).IsNone))
        remembers (fun root -> Assert.True((FSharpWorkspace.optionsFor root fsproj).IsSome))
        remembers (fun root -> Assert.Equal(fsproj, FSharpWorkspace.projectFilePath root fsproj))
        remembers (fun root -> FSharpWorkspace.applyDidChange root fsproj "unsaved")
    finally
        cleanup dir
}

/// FCS reports compiler-synthesised constructs with a range that names no file.
/// Turning one into a navigation target would send the editor to a file that
/// does not exist, so it must produce no location at all.
[<Fact>]
let ``a range that names no file never becomes a navigation target`` () =
    let anonymous = Range.mkRange "" (Position.mkPos 1 0) (Position.mkPos 1 4)
    // A full path on THIS platform: FCS normalizes every file it is given, so
    // `/src/Real.fs` comes back as `C:\src\Real.fs` on Windows.
    let realFile = NativePaths.Temp("src", "Real.fs")
    let real = Range.mkRange realFile (Position.mkPos 3 2) (Position.mkPos 3 8)

    Assert.True((FSharpWorkspace.rangeToLocation anonymous).IsNone)

    match FSharpWorkspace.rangeToLocation real with
    | None -> failwith "a range with a real file must produce a location"
    | Some location ->
        // Ranges are 1-based, LSP locations are 0-based.
        Assert.Equal(realFile, location.FilePath)
        Assert.Equal(2, location.Line)
        Assert.Equal(2, location.Character)
        Assert.Equal(8, location.EndCharacter)

/// Analyzer defaults must stay conservative until the host configures them:
/// dead-code on (it is the useful half) but monorepo off, so an unused PUBLIC
/// symbol is never reported — in a library it is the API, not dead code.
/// [ANALYZERS-DEADCODE-SEVERITY]
[<Fact>]
let ``analyzer configuration defaults preserve the public API`` () =
    let defaults = FSharpAnalyzers.AnalyzerConfig.Default

    Assert.True(defaults.DeadCodeEnabled)
    Assert.False(defaults.Monorepo)

    let configured = FSharpAnalyzers.AnalyzerConfig.Create(false, true)

    Assert.False(configured.DeadCodeEnabled)
    Assert.True(configured.Monorepo)
