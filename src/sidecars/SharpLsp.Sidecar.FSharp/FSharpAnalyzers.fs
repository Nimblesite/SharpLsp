/// Novel F# static analyzers that run on top of the FCS compiler diagnostics
/// surfaced by `workspace/diagnostics`. These go beyond what FsAutoComplete /
/// Ionide ships:
///
///   * [ANALYZERS-DEADCODE-SEVERITY] — monorepo-wide dead-code detection. A symbol whose
///     only use is its own definition is dead. When the workspace is declared a
///     **monorepo** (`[analyzers] monorepo = true` in `sharplsp.toml`), the whole
///     repository is the world, so an unused *public* symbol is genuinely dead and
///     is reported as an **error**. Outside monorepo mode, public symbols are
///     assumed to be an external API and only private/internal dead code is
///     surfaced (as a warning). FSAC's unused-symbol detection is file-local and
///     never errors — this is project-wide and gate-able.
///
/// Diagnostics reuse the [DiagnosticResult] wire shape so the
/// `workspace/diagnostics` handler can merge analyzer output with the compiler
/// diagnostics with zero conversion.
module SharpLsp.Sidecar.FSharp.FSharpAnalyzers

open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Symbols
open FSharp.Compiler.Text

/// Analyzer settings, populated from the `[analyzers]` section of `sharplsp.toml`
/// and pushed to the sidecar by the host via the `analyzers/configure` request.
[<NoComparison; NoEquality>]
type AnalyzerConfig =
    { /// Whether the dead-code analyzer runs at all.
      DeadCodeEnabled: bool
      /// Whether the workspace is the entire world (monorepo). When true, unused
      /// public symbols are dead-code errors; when false they are skipped.
      Monorepo: bool
      /// Whether the declaring project is referenced from C#, whose callers FCS cannot
      /// see: its public symbols can never be proven unused (#617). [ANALYZERS-TRUTH]
      SharedAcrossLanguages: bool }

    /// Conservative defaults: dead-code on, monorepo off (public API preserved).
    static member Default =
        { DeadCodeEnabled = true; Monorepo = false; SharedAcrossLanguages = false }

    /// Build a config from the wire flags the host pushes via `analyzers/configure`.
    static member Create(deadCode: bool, monorepo: bool) =
        { DeadCodeEnabled = deadCode; Monorepo = monorepo; SharedAcrossLanguages = false }

/// Stable identity for a declaration site, used to test whether a symbol is
/// referenced anywhere. Two uses of the same symbol share a declaration range.
let private rangeKey (r: range) =
    (r.FileName, r.StartLine, r.StartColumn, r.EndLine, r.EndColumn)

/// True when `mfv` carries `[<EntryPoint>]` (an `main` is invoked by the runtime,
/// never by code, so it must never be flagged as dead).
let private hasEntryPointAttr (mfv: FSharpMemberOrFunctionOrValue) =
    mfv.Attributes
    |> Seq.exists (fun a -> a.AttributeType.DisplayName = "EntryPointAttribute")

/// Only module-level values, functions, and members are dead-code candidates.
/// Locals, parameters, constructors, overrides/interface impls, property
/// accessors, compiler-generated symbols, and entry points are excluded to keep
/// the signal high (those are either invoked indirectly or already handled by FCS).
let private isDeadCodeCandidate (mfv: FSharpMemberOrFunctionOrValue) =
    mfv.IsModuleValueOrMember
    && not mfv.IsCompilerGenerated
    && not mfv.IsConstructor
    && not mfv.IsOverrideOrExplicitInterfaceImplementation
    && not mfv.IsPropertyGetterMethod
    && not mfv.IsPropertySetterMethod
    && not (hasEntryPointAttr mfv)

/// Build a wire diagnostic from a 1-based FCS range (LSP positions are 0-based).
let buildDiagnostic
    (code: string)
    (severity: string)
    (message: string)
    (r: range)
    : DiagnosticResult =
    { FilePath = r.FileName
      StartLine = r.StartLine - 1
      StartCharacter = r.StartColumn
      EndLine = r.EndLine - 1
      EndCharacter = r.EndColumn
      Message = message
      Severity = severity
      Code = code
      HelpLink = SharpLsp.Sidecar.Common.RuleDocumentation.For code
      Tags = DiagnosticTags.ofCode code }

/// Classify a dead declaration into a diagnostic, honoring the monorepo gate.
let private classifyDead
    (config: AnalyzerConfig)
    (symbol: FSharpSymbol)
    (declRange: range)
    : DiagnosticResult option =
    match symbol with
    | :? FSharpMemberOrFunctionOrValue as mfv when isDeadCodeCandidate mfv ->
        let isPublic = mfv.Accessibility.IsPublic
        // Public symbols are only dead when the monorepo is the whole world, and never
        // provably so when C# — whose callers FCS cannot see — references the project.
        if isPublic && (not config.Monorepo || config.SharedAcrossLanguages) then
            None
        else
            let severity = if config.Monorepo then "Error" else "Warning"
            let scope = if isPublic then "public " else ""
            let where =
                if config.Monorepo then "anywhere in the monorepo" else "in the project"
            let message =
                sprintf "Dead code: %s'%s' is never used %s." scope mfv.DisplayName where
            Some(buildDiagnostic "SLSPF0101" severity message declRange)
    | _ -> None

/// [ANALYZERS-DEADCODE-SEVERITY] Project-wide dead-code diagnostics. A declaration is
/// dead when no *non-definition* use of the same symbol exists in the project.
/// `allUses` comes from `FSharpCheckProjectResults.GetAllUsesOfAllSymbols()`.
let deadCodeDiagnostics
    (config: AnalyzerConfig)
    (allUses: FSharpSymbolUse[])
    : DiagnosticResult list =
    if not config.DeadCodeEnabled then
        []
    else
        let referenced =
            allUses
            |> Array.choose (fun su ->
                if su.IsFromDefinition then None
                else su.Symbol.DeclarationLocation |> Option.map rangeKey)
            |> Set.ofArray
        allUses
        |> Array.choose (fun su ->
            if not su.IsFromDefinition then
                None
            else
                match su.Symbol.DeclarationLocation with
                | Some declRange when not (referenced.Contains(rangeKey declRange)) ->
                    classifyDead config su.Symbol declRange
                | _ -> None)
        |> Array.toList
        |> List.distinctBy (fun d -> (d.FilePath, d.StartLine, d.StartCharacter))

/// Compare two paths for identity, tolerant of casing, relative segments and
/// Windows extended-length (`\\?\`) prefixes. Delegates to the shared sidecar
/// helper so C# and F# agree on path identity, and comparing one path with many
/// resolves each folder once. [GitHub #110]
let samePath (a: string) : string -> bool =
    let paths = SharpLsp.Sidecar.Common.NativePaths.Comparer
    fun b -> paths.AreEqual(a, b)

/// Dead-code diagnostics scoped to a single file. The analysis itself is
/// project-wide, but `workspace/diagnostics` is pulled per file, so only the
/// declarations that physically live in `filePath` are returned.
let deadCodeDiagnosticsForFile
    (config: AnalyzerConfig)
    (allUses: FSharpSymbolUse[])
    (filePath: string)
    : DiagnosticResult list =
    let inFile = samePath filePath
    deadCodeDiagnostics config allUses
    |> List.filter (fun d -> inFile d.FilePath)

/// The analyzers the host configured, or none when it switched them off.
/// [DIAG-CATEGORIES-ANALYZER]
let configured (state: FSharpWorkspace.FSharpWorkspaceState) =
    if state.AnalyzersEnabled.Value then
        Some(AnalyzerConfig.Create(state.DeadCodeEnabled.Value, state.Monorepo.Value))
    else
        None

/// [ANALYZERS-DEADCODE-SEVERITY] The dead declarations in `filePath`, judged against every
/// use in the query scope: the whole monorepo when it is the world, else the declaring
/// project alone. The diagnostics and the "Remove unused" fix share it, so the reported
/// range and the offered fix never disagree. Empty until a workspace loads, or when off.
let deadCodeInFile (workspace: FSharpWorkspace.FSharpWorkspaceState) (config: AnalyzerConfig) (filePath: string) ct =
    task {
        if not workspace.IsLoaded.Value || not config.DeadCodeEnabled then
            return []
        else
            let scope = FSharpWorkspace.queryScope workspace filePath
            let projects = if config.Monorepo then scope else List.truncate 1 scope
            let shared =
                scope
                |> List.tryHead
                |> Option.exists (fun own -> workspace.CrossLanguage.Value.Contains own.ProjectFileName)
            let config = { config with SharedAcrossLanguages = shared }
            let! checkedProjects = FSharpWorkspace.checkAllWithCancellation workspace projects ct
            let uses = checkedProjects |> Seq.collect _.GetAllUsesOfAllSymbols() |> Array.ofSeq
            return deadCodeDiagnosticsForFile config uses filePath
    }

// ── File-local FCS analyzers (FSAC parity) ──────────────────────────

/// A 1-based line accessor over file source. Re-exported from
/// [FSharpLocalAnalysis] so the implementation stays single-sourced.
let lineGetter (source: string) : int -> string =
    FSharpLocalAnalysis.lineGetter source

/// [ANALYZERS-FSAC-UNUSED-OPEN] Unused `open` declarations, surfaced as hints so the
/// editor can grey them out and offer removal (FSAC's "remove unused open").
let unusedOpenDiagnostics (ranges: range list) : DiagnosticResult list =
    ranges
    |> List.map (buildDiagnostic "SLSPF0102" "Hint" "Unused 'open' statement; safe to remove.")

/// [ANALYZERS-FSAC-SIMPLIFY-NAME] Redundant qualifiers that can be shortened (FSAC's
/// "simplify name" / "remove redundant qualifier").
let simplifyNameDiagnostics (items: (range * string) list) : DiagnosticResult list =
    items
    |> List.map (fun (r, relativeName) ->
        let message =
            sprintf "Redundant qualifier; '%s' is sufficient here." relativeName
        buildDiagnostic "SLSPF0103" "Hint" message r)

/// Run the file-local FCS analyzers (unused opens, simplifiable names) and return
/// their diagnostics. These are always-on hints, independent of the dead-code gate.
/// The raw findings come from the shared [FSharpLocalAnalysis], so the always-on
/// hints and the "Remove unused open"/"Simplify name" code fixes never diverge.
let fileAnalyzerDiagnostics
    (check: FSharpCheckFileResults)
    (source: string)
    : Async<DiagnosticResult list> =
    async {
        let! findings = FSharpLocalAnalysis.getFileAnalyzerFindings check source

        return
            unusedOpenDiagnostics findings.UnusedOpens
            @ simplifyNameDiagnostics findings.SimplifiableNames
    }
