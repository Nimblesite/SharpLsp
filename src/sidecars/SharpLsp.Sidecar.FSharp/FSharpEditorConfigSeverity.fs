/// `.editorconfig` severities (`dotnet_diagnostic.<id>.severity`) for SharpLsp's own F#
/// analyzer rules, evaluated by Roslyn so sections, globs and `root = true` resolve
/// exactly as `dotnet build` resolves them for C#. [FIXALL-ENFORCE]
module SharpLsp.Sidecar.FSharp.FSharpEditorConfigSeverity

open System
open System.IO
open Microsoft.CodeAnalysis
open Microsoft.CodeAnalysis.Diagnostics
open SharpLsp.Sidecar.Common

/// A config file the evaluator can read; one that vanished or is unreadable mid-walk is
/// skipped (and logged) so the other files still govern.
let private read path =
    try
        Some(AnalyzerConfig.Parse(File.ReadAllText path, path))
    with
    | :? IOException
    | :? UnauthorizedAccessException as error ->
        Serilog.Log.Warning(error, "Skipping unreadable .editorconfig {Path}", path)
        None

/// Every ancestor `.editorconfig` of `filePath`; Roslyn stops the cascade at `root = true`.
let private configsFor filePath =
    NativePaths.AncestorFiles(filePath, ".editorconfig") |> Seq.choose read |> List.ofSeq

/// `finding` as rated by `rating`; `none` suppresses it, `default` keeps its own severity.
let private rerate (finding: DiagnosticResult) rating =
    match rating with
    | ReportDiagnostic.Suppress -> None
    | ReportDiagnostic.Error -> Some { finding with Severity = "Error" }
    | ReportDiagnostic.Warn -> Some { finding with Severity = "Warning" }
    | ReportDiagnostic.Info -> Some { finding with Severity = "Info" }
    | ReportDiagnostic.Hidden -> Some { finding with Severity = "Hint" }
    | _ -> Some finding

/// Every finding in `filePath` at the severity its `.editorconfig` sets for its rule.
let apply (filePath: string) (findings: DiagnosticResult list) : DiagnosticResult list =
    match findings, configsFor filePath with
    | [], _
    | _, [] -> findings
    | _, configs ->
        let ratings = AnalyzerConfigSet.Create(configs).GetOptionsForSourcePath(filePath).TreeOptions

        findings
        |> List.choose (fun finding ->
            match ratings.TryGetValue finding.Code with
            | true, rating -> rerate finding rating
            | _ -> Some finding)
