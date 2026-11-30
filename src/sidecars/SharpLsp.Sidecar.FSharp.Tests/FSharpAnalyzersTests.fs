/// Pure unit tests for the dead-code analyzer's FCS-independent surface
/// ([ANALYZERS-DEADCODE-SEVERITY]). The semantic, project-wide behavior is covered by
/// the IPC end-to-end suite; these lock in the config, path, and range-mapping
/// helpers that the e2e fixtures cannot easily drive.
module SharpLsp.Sidecar.FSharp.Tests.FSharpAnalyzersTests

open Xunit
open FSharp.Compiler.Text
open SharpLsp.Sidecar.FSharp
open SharpLsp.Sidecar.Common

[<Fact>]
let ``Default config enables dead-code and disables monorepo`` () =
    let cfg = FSharpAnalyzers.AnalyzerConfig.Default
    Assert.True(cfg.DeadCodeEnabled)
    Assert.False(cfg.Monorepo)

[<Fact>]
let ``Create config carries the supplied flags`` () =
    let cfg = FSharpAnalyzers.AnalyzerConfig.Create(false, true)
    Assert.False(cfg.DeadCodeEnabled)
    Assert.True(cfg.Monorepo)

[<Fact>]
let ``samePath is true for identical paths`` () =
    Assert.True(FSharpAnalyzers.samePath "/tmp/Foo.fs" "/tmp/Foo.fs")

[<Fact>]
let ``samePath normalizes relative segments`` () =
    Assert.True(FSharpAnalyzers.samePath "/tmp/sub/../Foo.fs" "/tmp/Foo.fs")

[<Fact>]
let ``samePath is false for different files`` () =
    Assert.False(FSharpAnalyzers.samePath "/tmp/Foo.fs" "/tmp/Bar.fs")

[<Fact>]
let ``samePath falls back to ordinal compare on invalid paths`` () =
    // A NUL byte defeats full-path resolution, so identity falls back to the raw spelling.
    let bad = "bad\000path.fs"
    Assert.True(FSharpAnalyzers.samePath bad bad)
    Assert.False(FSharpAnalyzers.samePath bad "other\000path.fs")

[<Fact>]
let ``buildDiagnostic maps a 1-based range to 0-based positions`` () =
    // FCS's mkRange normalizes file names to native full paths (on Windows,
    // `/tmp/X.fs` becomes `C:\tmp\X.fs`), so anchor the fixture to a path
    // that is already in native full form on every platform.
    let path =
        NativePaths.Temp("X.fs")

    let r = Range.mkRange path (Position.mkPos 5 2) (Position.mkPos 5 9)
    let d = FSharpAnalyzers.buildDiagnostic "SLSPF0101" "Warning" "msg" r
    Assert.Equal(path, d.FilePath)
    Assert.Equal(4, d.StartLine)
    Assert.Equal(2, d.StartCharacter)
    Assert.Equal(4, d.EndLine)
    Assert.Equal(9, d.EndCharacter)
    Assert.Equal("SLSPF0101", d.Code)
    Assert.Equal("Warning", d.Severity)
    Assert.Equal("msg", d.Message)
    // [ANALYZERS-DIAGNOSTICS]: the rule links to its documentation, as codeDescription.href.
    Assert.Equal("https://sharplsp.dev/docs/diagnostics/#dead-code", d.HelpLink)
    let other = FSharpAnalyzers.buildDiagnostic "SLSPF0102" "Warning" "msg" r
    Assert.Equal("", other.HelpLink)

[<Fact>]
let ``deadCodeDiagnostics returns empty when disabled`` () =
    let cfg = FSharpAnalyzers.AnalyzerConfig.Create(false, true)
    Assert.Empty(FSharpAnalyzers.deadCodeDiagnostics cfg [||])

[<Fact>]
let ``deadCodeDiagnostics returns empty for no symbol uses`` () =
    Assert.Empty(FSharpAnalyzers.deadCodeDiagnostics FSharpAnalyzers.AnalyzerConfig.Default [||])

[<Fact>]
let ``deadCodeDiagnosticsForFile returns empty for no symbol uses`` () =
    let result =
        FSharpAnalyzers.deadCodeDiagnosticsForFile
            FSharpAnalyzers.AnalyzerConfig.Default [||] "/tmp/X.fs"
    Assert.Empty(result)

[<Fact>]
let ``lineGetter returns the 1-based line and empty out of range`` () =
    let get = FSharpAnalyzers.lineGetter "alpha\nbeta\ngamma"
    Assert.Equal("alpha", get 1)
    Assert.Equal("beta", get 2)
    Assert.Equal("gamma", get 3)
    Assert.Equal("", get 0)
    Assert.Equal("", get 99)

[<Fact>]
let ``lineGetter normalizes CRLF endings`` () =
    let get = FSharpAnalyzers.lineGetter "one\r\ntwo"
    Assert.Equal("one", get 1)
    Assert.Equal("two", get 2)

[<Fact>]
let ``unusedOpenDiagnostics builds a hint per range`` () =
    let r = Range.mkRange "/tmp/O.fs" (Position.mkPos 3 0) (Position.mkPos 3 16)
    let diags = FSharpAnalyzers.unusedOpenDiagnostics [ r ]
    Assert.Equal(1, diags.Length)
    Assert.Equal("SLSPF0102", diags[0].Code)
    Assert.Equal("Hint", diags[0].Severity)
    Assert.Equal(2, diags[0].StartLine)
    Assert.Contains("open", diags[0].Message)

[<Fact>]
let ``unusedOpenDiagnostics is empty for no ranges`` () =
    Assert.Empty(FSharpAnalyzers.unusedOpenDiagnostics [])

[<Fact>]
let ``simplifyNameDiagnostics names the redundant qualifier`` () =
    let r = Range.mkRange "/tmp/Q.fs" (Position.mkPos 4 0) (Position.mkPos 4 12)
    let diags = FSharpAnalyzers.simplifyNameDiagnostics [ (r, "DateTime") ]
    Assert.Equal(1, diags.Length)
    Assert.Equal("SLSPF0103", diags[0].Code)
    Assert.Equal("Hint", diags[0].Severity)
    Assert.Contains("DateTime", diags[0].Message)
    Assert.Contains("Redundant", diags[0].Message)

/// [FIXALL-ENFORCE] `.editorconfig` re-rates each analyzer rule for the file it governs:
/// every Roslyn severity maps to its wire name, `none` drops the finding, unrated rules
/// keep theirs, a nested `root = true` stops the cascade, and no config changes nothing.
[<Fact>]
let ``editorconfig severities re-rate analyzer findings per file`` () =
    let root = NativePaths.Temp("sharplsp-editorconfig-" + string (System.Guid.NewGuid()))
    let nested = NativePaths.Resolve(root, "Nested")
    System.IO.Directory.CreateDirectory nested |> ignore

    try
        let finding code file =
            FSharpAnalyzers.buildDiagnostic code "Hint" "m" (Range.mkRange file (Position.mkPos 1 0) (Position.mkPos 1 1))

        let rated file =
            [ "SLSPF0101"; "SLSPF0102"; "SLSPF0103"; "SLSPF0104"; "SLSPF0105"; "SLSPF0106" ]
            |> List.map (fun code -> finding code file)
            |> FSharpEditorConfigSeverity.apply file
            |> List.map (fun d -> d.Code, d.Severity)

        let top = NativePaths.Resolve(root, "Top.fs")
        let inner = NativePaths.Resolve(nested, "Inner.fs")
        Assert.Equal(6, (rated top).Length)
        Assert.All(rated top, fun (_, severity) -> Assert.Equal("Hint", severity))

        System.IO.File.WriteAllText(
            NativePaths.Resolve(root, ".editorconfig"),
            "root = true\n[*.fs]\ndotnet_diagnostic.SLSPF0101.severity = error\ndotnet_diagnostic.SLSPF0102.severity = warning\n"
            + "dotnet_diagnostic.SLSPF0103.severity = suggestion\ndotnet_diagnostic.SLSPF0104.severity = silent\n"
            + "dotnet_diagnostic.SLSPF0105.severity = none\n[*.fsx]\ndotnet_diagnostic.SLSPF0106.severity = error\n"
        )

        let expected =
            [ "SLSPF0101", "Error"; "SLSPF0102", "Warning"; "SLSPF0103", "Info"; "SLSPF0104", "Hint"; "SLSPF0106", "Hint" ]

        Assert.Equal<(string * string) list>(expected, rated top)
        Assert.Equal<(string * string) list>(expected, rated inner)

        System.IO.File.WriteAllText(
            NativePaths.Resolve(nested, ".editorconfig"),
            "root = true\n[*.fs]\ndotnet_diagnostic.SLSPF0102.severity = error\n"
        )

        let innerRated = rated inner
        Assert.Contains(("SLSPF0102", "Error"), innerRated)
        Assert.Contains(("SLSPF0101", "Hint"), innerRated)
        Assert.Contains(("SLSPF0105", "Hint"), innerRated)
        Assert.Equal<(string * string) list>(expected, rated top)
    finally
        System.IO.Directory.Delete(root, true)
