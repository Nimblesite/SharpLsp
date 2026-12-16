/// Real FSharpLint findings from the same current FCS check as compiler diagnostics.
/// Implements [DIAG-CATEGORIES-ANALYZER], [DIAG-TRUTH-GUARANTEES].
module SharpLsp.Sidecar.FSharp.FSharpLintDiagnostics

open System.Threading
open FSharp.Compiler.CodeAnalysis
open FSharpLint.Application
open SharpLsp.Sidecar.Common

/// A source inherits the closest configuration, independent of process working directory.
[<TailCall>]
let rec private configuration directory =
    if System.String.IsNullOrEmpty directory then
        Configuration FSharpLint.Framework.Configuration.defaultConfiguration
    else
        let candidate = NativePaths.Resolve(directory, FSharpLint.Framework.Configuration.SettingsFileName)
        if System.IO.File.Exists candidate then FromFile candidate
        else configuration (NativePaths.DirectoryOf directory)

/// Upstream can signal a failed rule and then return Success []; preserve that failure.
let private execute file information config (ct: CancellationToken) =
    let mutable failure = None
    let parameters =
        { OptionalLintParameters.Default with
            Configuration = config; CancellationToken = Some ct
            ReportLinterProgress = Some(function
                | Failed(_, error) -> failure <- Some(error.GetType().Name)
                | _ -> ()) }
    ct.ThrowIfCancellationRequested()
    let result = lintParsedFile parameters information file
    ct.ThrowIfCancellationRequested()
    match result, failure with
    | _, Some reason -> Error reason
    | LintResult.Failure _, _ -> Error "F# lint analysis did not complete."
    | LintResult.Success warnings, _ -> Ok warnings

/// A failed analyzer remains visible without discarding fresh compiler findings.
let private failure file (reason: string) =
    Serilog.Log.Warning("F# lint analysis failed: {FailureKind}", reason)
    { FilePath = file; StartLine = 0; StartCharacter = 0; EndLine = 0; EndCharacter = 0
      Message = "F# lint analysis did not complete. Check the lint configuration and SharpLsp output."
      Severity = "Warning"; Code = "SLSPF0104"; HelpLink = ""; Tags = [||] }

/// The stable FSharpLint rule page: every FLxxxx rule is documented at this
/// address ([DIAG-CATEGORIES-ANALYZER]).
let private ruleHelpLink (ruleIdentifier: string) =
    $"https://fsprojects.github.io/FSharpLint/how-tos/rules/{ruleIdentifier}.html"

/// Rule identity and source range come directly from FSharpLint, without guessing from text.
let private findings file (parsed: FSharpParseFileResults, checkedFile, source) (ct: CancellationToken) =
    try
        let information =
            { Source = source; Ast = parsed.ParseTree
              TypeCheckResults = Some checkedFile; ProjectCheckResults = None }
        match execute file information (configuration (NativePaths.DirectoryOf file)) ct with
        | Error reason -> [failure file reason]
        | Ok warnings -> warnings |> List.map (fun warning ->
            let diagnostic =
                FSharpAnalyzers.buildDiagnostic warning.RuleIdentifier "Warning" warning.Details.Message warning.Details.Range
            { diagnostic with HelpLink = ruleHelpLink warning.RuleIdentifier })
    with error when not ct.IsCancellationRequested -> [failure file (error.GetType().Name)]

/// Cancellation and failed rules must not leak their state into the next source.
let private resetRules () =
    FSharpLint.Rules.CyclomaticComplexity.cleanup ()
    FSharpLint.Rules.NestedStatements.cleanup ()
    FSharpLint.Rules.FailwithBadUsage.cleanup ()

/// One run over `file`. Upstream rules keep state of their own for the whole process, so a
/// run excludes every other, whichever sidecar it is for, on an object upstream shares too.
let private runAlone file checkedFile ct =
    lock FSharpLint.Framework.Configuration.defaultConfiguration (fun () ->
        try findings file checkedFile ct
        finally resetRules ())

/// Serialize only the stateful linter; compiler checks keep their existing cancellation path.
/// `turn` queues this sidecar's files without holding a thread, and gives up when cancelled.
let get (turn: SemaphoreSlim) file checkedFile (ct: CancellationToken) =
    task {
        do! turn.WaitAsync ct
        try return runAlone file checkedFile ct
        finally turn.Release() |> ignore
    }
