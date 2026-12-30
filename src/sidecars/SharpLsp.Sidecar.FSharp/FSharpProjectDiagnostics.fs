/// Compiler diagnostics that belong to the project rather than a user source.
/// Implements [DIAG-CATEGORIES-COMPILER] without retaining computed results.
module SharpLsp.Sidecar.FSharp.FSharpProjectDiagnostics

open System.Threading
open FSharp.Compiler.Diagnostics
open SharpLsp.Sidecar.Common
open SharpLsp.Sidecar.FSharp
open Serilog

/// The same compiler severity mapping is used for source and project reports.
let private severity (diagnostic: FSharpDiagnostic) =
    match diagnostic.Severity with
    | FSharpDiagnosticSeverity.Error -> "Error"
    | FSharpDiagnosticSeverity.Warning -> "Warning"
    | FSharpDiagnosticSeverity.Info -> "Info"
    | _ -> "Hint"

/// Global failures have a useful zero-length location on the owning project.
let private coordinates projectScope (diagnostic: FSharpDiagnostic) =
    let range = diagnostic.Range
    if projectScope then 0, 0, 0, 0
    else range.StartLine - 1, range.StartColumn, range.EndLine - 1, range.EndColumn

/// Map one compiler diagnostic through the canonical source/project mapper.
let compilerDiagnostic filePath projectScope (diagnostic: FSharpDiagnostic) : DiagnosticResult =
    let startLine, startCharacter, endLine, endCharacter = coordinates projectScope diagnostic
    let code = $"FS{diagnostic.ErrorNumber:D4}"
    { FilePath = filePath
      StartLine = startLine
      StartCharacter = startCharacter
      EndLine = endLine
      EndCharacter = endCharacter
      Message = diagnostic.Message
      Severity = severity diagnostic
      Code = code
      // F# compiler messages have no guaranteed stable page: many FS codes 404 on
      // learn.microsoft.com, so no link is safer than a dead one ([DIAG-CATEGORIES-ANALYZER]).
      HelpLink = ""
      Tags = DiagnosticTags.ofCode code }

/// Source-file failures are answered by their existing document query, once.
let internal belongsToProject (paths: PathIdentity) (options: FSharp.Compiler.CodeAnalysis.FSharpProjectOptions) (diagnostic: FSharpDiagnostic) =
    options.SourceFiles
    |> Array.exists (fun source -> paths.AreEqual(source, diagnostic.FileName))
    |> not

/// Compiler setup failures are exposed by the first file's background check,
/// even when ParseAndCheckProject reports an empty diagnostic array.
let private configurationDiagnostics (state: FSharpWorkspace.FSharpWorkspaceState) (options: FSharp.Compiler.CodeAnalysis.FSharpProjectOptions) ct =
    task {
        match options.SourceFiles |> Array.tryHead with
        | None -> return [||]
        | Some source ->
            let! _, check = FSharpCompilerCall.run state.Checker options (state.Checker.GetBackgroundCheckResultsForFileInProject(source, options)) ct
            return check.Diagnostics |> Array.filter (belongsToProject state.Paths options)
    }

/// Preserve distinct compiler findings while combining its diagnostic streams.
let internal diagnosticIdentity (diagnostic: FSharpDiagnostic) =
    let range = diagnostic.Range
    diagnostic.ErrorNumber, diagnostic.Severity, range, diagnostic.Message

/// FCS supplies no structured identity for FS0078/FS0084; correlate only actual reference arguments.
let private canonicalReferences (options: FSharp.Compiler.CodeAnalysis.FSharpProjectOptions) (diagnostics: FSharpDiagnostic array) =
    let references = options.OtherOptions
                     |> Array.choose (FSharpProjectLoading.flagValue [ "-r:"; "--reference:" ])
                     |> Array.map snd
    let resolved = references |> Array.filter (fun reference ->
        diagnostics |> Array.exists (fun diagnostic ->
            diagnostic.ErrorNumber = 84 && NativePaths.DiagnosticQuotesPath(diagnostic.Message, reference)))
    diagnostics |> Array.filter (fun diagnostic ->
        diagnostic.ErrorNumber <> 78 || not (resolved |> Array.exists (fun reference ->
            NativePaths.DiagnosticQuotesPath(diagnostic.Message, reference))))

/// All diagnostic APIs use the same wired project snapshot and honor cancellation.
let private checkProject (state: FSharpWorkspace.FSharpWorkspaceState) options ct =
    task {
        let _, optionDiagnostics = state.Checker.GetParsingOptionsFromProjectOptions options
        let! project = FSharpCompilerCall.run state.Checker options (state.Checker.ParseAndCheckProject options) ct
        let! configuration = configurationDiagnostics state options ct
        return Array.concat [ Array.ofList optionDiagnostics; project.Diagnostics; configuration ]
               |> Array.distinctBy diagnosticIdentity
    }

/// Log compiler identity and counts without source content.
let private logResults (paths: PathIdentity) (options: FSharp.Compiler.CodeAnalysis.FSharpProjectOptions) (diagnostics: FSharpDiagnostic array) =
    for diagnostic in diagnostics do
        let range = diagnostic.Range
        Log.Debug("Project compiler diagnostic {Code} SourceOwned={SourceOwned} StartLine={StartLine}",
            diagnostic.ErrorNumber, not (belongsToProject paths options diagnostic), range.StartLine)
    Log.Debug("Project compiler check completed with {DiagnosticCount} diagnostics and {OptionCount} options",
        diagnostics.Length, options.OtherOptions.Length)

/// Surface a failed project restore as a project-file diagnostic only ([DIAG-RESTORE]).
let private restoreFailure (state: FSharpWorkspace.FSharpWorkspaceState) (projectPath: string) =
    match state.RestoreFailures.Value with
    | null -> None
    | failures ->
        match failures.TryGetValue projectPath with
        | true, reason ->
            Some
                [| { FilePath = projectPath
                     StartLine = 0
                     StartCharacter = 0
                     EndLine = 0
                     EndCharacter = 0
                     Message = reason
                     Severity = "Error"
                     Code = "SLSPF0001"
                     HelpLink = ""
                     Tags = Array.empty } |]
        | _ -> None

/// Compile only the requested current project; unresolved owners remain errors.
let getDiagnostics (state: FSharpWorkspace.FSharpWorkspaceState) projectPath (ct: CancellationToken) =
    task {
        match restoreFailure state projectPath with
        | Some diagnostics -> return Ok diagnostics
        | None ->
            match FSharpDiagnosticInputs.project state projectPath with
            | Error reason -> return Error reason
            | Ok options ->
                let! diagnostics = checkProject state options ct
                logResults state.Paths options diagnostics
                return diagnostics
                       |> Array.filter (belongsToProject state.Paths options)
                       |> canonicalReferences options
                       |> Array.map (compilerDiagnostic options.ProjectFileName true)
                       |> Ok
    }
