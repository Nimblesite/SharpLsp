/// Real compiler IPC must retain current compiler errors through lint failure and recovery.
/// Implements [DIAG-CATEGORIES-ANALYZER] and [DIAG-TRUTH-GUARANTEES] (GitHub #469).
module SharpLsp.Sidecar.FSharp.Tests.FSharpLintDiagnosticsTests

open System.IO
open Xunit
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.FSharp.Tests.FSharpDiagnosticsDocumentsTests
open SharpLsp.Sidecar.FSharp.Tests.FSharpScriptDiagnosticsTests

type LintFailureDiagnosticsTests(fixture: EngineDiagnosticsFixture) =
    let config = NativePaths.Resolve(fixture.Dir, "fsharplint.json")
    let broken = "module TestProject.Valid\nlet answer: int = \"broken\"\nlet negate value = not (value = 1)\n"
    let clean = "module TestProject.Valid\nlet answer: int = 42\nlet negate value = value <> 1\n"
    let valid = """{"hints":{"add":["not (a = b) ===> a <> b"]}}"""

    interface IClassFixture<EngineDiagnosticsFixture>

    member private _.Change(source) = task {
        let! response = fixture.DidChange(fixture.Valid, source)
        Assert.Null(response.Error)
    }

    member private _.Failure(expected) = task {
        let! diagnostics = fixture.Diagnostics(fixture.Valid)
        let failures = diagnostics |> Array.filter (fun item -> item.Code = "SLSPF0104")
        if expected then
            let failure = Assert.Single(failures)
            Assert.Equal("Warning", failure.Severity)
            Assert.True(NativePaths.AreEqual(fixture.Valid, failure.FilePath))
            Assert.Equal((0, 0, 0, 0), (failure.StartLine, failure.StartCharacter, failure.EndLine, failure.EndCharacter))
            Assert.Contains("did not complete", failure.Message)
        else
            Assert.Empty(failures)
        return diagnostics
    }

    member private _.Compiler(code) = task {
        let! errors = assertErrors fixture fixture.Valid code
        for error in errors do
            Assert.Equal(1, error.StartLine)
            // F# compiler messages have no guaranteed stable page; a dead link is
            // worse than none ([DIAG-CATEGORIES-ANALYZER]).
            Assert.Equal("", error.HelpLink)
    }

    [<Theory>]
    [<InlineData("{")>]
    [<InlineData("""{"hints":{"add":["not a valid hint?"]}}""")>]
    member this.``invalid lint config preserves fresh compiler truth and recovers in the same IPC session``(invalid: string) = task {
        File.WriteAllText(config, invalid)
        do! this.Change(broken)
        let! _ = this.Failure(true)
        do! this.Compiler(Some "FS0001")
        File.WriteAllText(config, valid)
        let! recovered = this.Failure(false)
        let hint = Assert.Single(recovered |> Array.filter (fun item -> item.Code = "FL0065"))
        Assert.Equal("Warning", hint.Severity)
        Assert.Equal(2, hint.StartLine)
        Assert.Equal("https://fsprojects.github.io/FSharpLint/how-tos/rules/FL0065.html", hint.HelpLink)
        do! this.Compiler(Some "FS0001")
        do! this.Change(clean)
        do! this.Compiler(None)
        File.WriteAllText(config, invalid)
        let! _ = this.Failure(true)
        do! this.Compiler(None)
    }

    /// FSharpLint's blocking-async rule reads the checked file's typed expression tree to
    /// look for an entry point, so the checker has to keep one: without it the rule throws
    /// and the whole file's lint is lost.
    [<Fact>]
    member this.``a rule that reads the typed expression tree completes and reports``() = task {
        let blocking = "module TestProject.Valid\nlet answer = async { return 42 } |> Async.RunSynchronously\n"

        // Interaction 1 — the rule runs to completion on a blocking call.
        File.WriteAllText(config, """{"noAsyncRunSynchronouslyInLibrary":{"enabled":true}}""")
        do! this.Change(blocking)
        let! found = this.Failure(false)
        Assert.DoesNotContain(found, fun item -> item.Message.Contains "did not complete")
        Assert.All(found, fun item -> Assert.True(NativePaths.AreEqual(fixture.Valid, item.FilePath)))
        do! this.Compiler(None)

        // Interaction 2 — code without the call reports nothing and still completes.
        do! this.Change(clean)
        let! quiet = this.Failure(false)
        Assert.Empty(quiet)
        do! this.Compiler(None)
    }

    /// All five FSharpLint files rewritten for FCS 43.13 record-spread AST shapes
    /// (Ast, AbstractSyntaxArray, FavourStaticEmptyFields, RecordFieldNames, Indentation)
    /// must run to completion and report real diagnostics on nominal and anonymous records (#602).
    [<Fact>]
    member this.``record and anonymous record lint rules run cleanly on FCS 43.13``() = task {
        let records =
            "module TestProject.Valid\n"
            + "type Sample =\n"
            + "    { badName: int\n"
            + "      Items: int list }\n"
            + "let nominal =\n"
            + "    { badName = 1\n"
            + "      Items = [] }\n"
            + "let anon: {| Items: int list |} = {| Items = [] |}\n"
        let lintConfig =
            """{"recordFieldNames":{"enabled":true,"config":{"naming":"PascalCase","underscores":"None"}},"favourStaticEmptyFields":{"enabled":true},"indentation":{"enabled":true}}"""

        // Interaction 1 — record definition, nominal record, and anonymous record trigger real rules without SLSPF0104.
        File.WriteAllText(config, lintConfig)
        do! this.Change(records)
        let! found = this.Failure(false)
        let naming = Assert.Single(found |> Array.filter (fun item -> item.Code = "FL0039"))
        Assert.Equal(2, naming.StartLine)
        let emptyFields = found |> Array.filter (fun item -> item.Code = "FL0076")
        Assert.Equal(2, emptyFields.Length)
        Assert.Contains(emptyFields, fun item -> item.StartLine = 6)
        Assert.Contains(emptyFields, fun item -> item.StartLine = 7)
        do! this.Compiler(None)

        // Interaction 2 — fixing naming and using List.empty clears every lint finding.
        let fixedRecords =
            "module TestProject.Valid\n"
            + "type Sample =\n"
            + "    { GoodName: int\n"
            + "      Items: int list }\n"
            + "let nominal =\n"
            + "    { GoodName = 1\n"
            + "      Items = List.empty }\n"
            + "let anon: {| Items: int list |} = {| Items = List.empty |}\n"
        do! this.Change(fixedRecords)
        let! cleared = this.Failure(false)
        Assert.Empty(cleared)
        do! this.Compiler(None)
    }
