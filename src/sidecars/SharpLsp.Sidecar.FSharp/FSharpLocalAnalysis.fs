/// Shared file-local FCS analysis: unused `open` declarations and simplifiable
/// (redundantly-qualified) names. Compiled before both consumers so they share a
/// single FCS call site:
///   * [FSharpCodeFixes] turns the findings into "Remove unused open" /
///     "Simplify name" code fixes ([ANALYZERS-FSAC-CODEFIX-UNUSED-OPEN]/[ANALYZERS-FSAC-CODEFIX-SIMPLIFY-NAME]);
///   * [FSharpAnalyzers] turns them into always-on diagnostic hints
///     ([ANALYZERS-FSAC-UNUSED-OPEN]/[ANALYZERS-FSAC-SIMPLIFY-NAME]).
/// Keeping one source of truth means hints and fixes can never disagree.
/// It also holds the declarations-in-scope lookup that completion and the
/// misspelled-name fix ([ANALYZERS-FSAC-CODEFIX-TYPO]) share.
/// Implements [ANALYZERS-FSAC-PARITY].
module SharpLsp.Sidecar.FSharp.FSharpLocalAnalysis

open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.EditorServices
open FSharp.Compiler.Text

/// A 1-based line accessor over file source (FCS line numbers are 1-based).
let lineGetter (source: string) : int -> string =
    let lines = source.Replace("\r\n", "\n").Split('\n')

    fun lineNumber ->
        if lineNumber >= 1 && lineNumber <= lines.Length then
            lines.[lineNumber - 1]
        else
            ""

/// The source text `r` covers, read through `line` (1-based): None when `r`
/// spans lines or reaches past its line, as a stale range does.
let textOf (line: int -> string) (r: range) : string option =
    let text = line r.StartLine

    if r.StartLine = r.EndLine && r.StartColumn <= r.EndColumn && r.EndColumn <= text.Length then
        Some(text.Substring(r.StartColumn, r.EndColumn - r.StartColumn))
    else
        None

/// The partial name before a 0-based caret and FCS's declarations there:
/// what completion lists, and what a misspelled name is matched against.
/// `entities` adds those of namespaces the file has not opened that the typed
/// prefix can name; without them
/// only the declarations in scope are listed.
let declarationsAt
    (parseResults: FSharpParseFileResults)
    (checkResults: FSharpCheckFileResults)
    (entities: string -> AssemblySymbol list)
    (lineText: string)
    (line: int)
    (character: int)
    : PartialLongName * DeclarationListItem array =
    // GetPartialLongNameEx wants the 0-based index of the last character before the caret.
    let partialName = QuickParse.GetPartialLongNameEx(lineText, min (character - 1) (lineText.Length - 1))
    let named () = entities partialName.PartialIdent
    let info = checkResults.GetDeclarationListInfo(Some parseResults, line + 1, lineText, partialName, named)
    partialName, info.Items

/// Raw file-local analyzer findings, before any diagnostic/edit conversion.
[<NoComparison; NoEquality>]
type FileAnalyzerFindings =
    { /// Ranges of `open` declarations that nothing in the file uses.
      UnusedOpens: range list
      /// Redundant qualifiers paired with the shorter relative name they reduce to.
      SimplifiableNames: (range * string) list }

/// Run FCS's file-local analyzers (`UnusedOpens`, `SimplifyNames`) once and return
/// the raw findings. Both the code-fix and diagnostics layers build on this.
let getFileAnalyzerFindings
    (check: FSharpCheckFileResults)
    (source: string)
    : Async<FileAnalyzerFindings> =
    async {
        let getLine = lineGetter source
        let! unusedOpens = UnusedOpens.getUnusedOpens (check, getLine)
        let! simplifiable = SimplifyNames.getSimplifiableNames (check, getLine)

        let simplifyItems =
            simplifiable |> Seq.map (fun s -> (s.Range, s.RelativeName)) |> List.ofSeq

        return
            { UnusedOpens = unusedOpens
              SimplifiableNames = simplifyItems }
    }
