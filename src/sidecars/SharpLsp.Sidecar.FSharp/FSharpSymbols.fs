/// Document symbols for the F# sidecar via FCS GetNavigationItems. Implements [FS-DOCSYMBOL].
/// Purely syntactic (parse-only) so it responds without a cracked project —
/// matching the host's "syntax-only" latency budget for textDocument/documentSymbol.
/// F# symbol-extraction contract [SE-FSHARP-SYMBOLS].
module SharpLsp.Sidecar.FSharp.FSharpSymbols

open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.EditorServices
open FSharp.Compiler.Syntax
open FSharp.Compiler.Text
open FSharp.Compiler.Tokenization
open Serilog

/// A document symbol in the sidecar's neutral domain shape. Maps onto the wire
/// DocumentSymbolResult, which the Rust host turns into an LSP DocumentSymbol.
/// Ranges are 0-based; `Sel*` is the identifier (selectionRange), the outer
/// range is the whole declaration body and always contains the selection.
type SymbolItem =
    { Name: string
      Kind: string
      StartLine: int
      StartCharacter: int
      EndLine: int
      EndCharacter: int
      SelStartLine: int
      SelStartCharacter: int
      SelEndLine: int
      SelEndCharacter: int
      Children: SymbolItem list }

/// Map an FCS glyph to a capitalized kind string the Rust host understands
/// (see `parse_document_symbol_kind` in src/sharplsp/src/document_symbols.rs).
let private kindOfGlyph (glyph: FSharpGlyph) : string =
    match glyph with
    | FSharpGlyph.NameSpace -> "Namespace"
    | FSharpGlyph.Module -> "Module"
    | FSharpGlyph.Class
    | FSharpGlyph.Type
    | FSharpGlyph.Typedef
    | FSharpGlyph.Exception -> "Class"
    | FSharpGlyph.Interface -> "Interface"
    | FSharpGlyph.Struct -> "Struct"
    | FSharpGlyph.Enum -> "Enum"
    | FSharpGlyph.EnumMember -> "EnumMember"
    | FSharpGlyph.Union -> "Enum"
    | FSharpGlyph.Delegate -> "Function"
    | FSharpGlyph.Method
    | FSharpGlyph.OverridenMethod
    | FSharpGlyph.ExtensionMethod -> "Function"
    | FSharpGlyph.Property -> "Property"
    | FSharpGlyph.Field -> "Field"
    | FSharpGlyph.Constant -> "Constant"
    | FSharpGlyph.Variable -> "Variable"
    | FSharpGlyph.TypeParameter -> "TypeParameter"
    | _ -> "Field"

/// FCS also uses the field glyph for let-functions; classify their real binding AST.
let private isFunctionAt (parseTree: ParsedInput) position =
    let visitor =
        { new SyntaxVisitorBase<bool>() with
            member _.VisitBinding(_path, _traverse, SynBinding(headPat = pattern; expr = expression)) =
                match pattern, expression with
                | SynPat.LongIdent(argPats = SynArgPats.Pats(_ :: _)), _
                | _, SynExpr.Lambda _ -> Some true
                | _ -> Some false }

    SyntaxTraversal.Traverse(position, parseTree, visitor) = Some true

/// Distinguish namespaces, modules, functions and values. [SE-FSHARP-SYMBOLS]
let private kindOf parseTree position (nav: NavigationItem) : string =
    match nav.Kind with
    | NavigationItemKind.Namespace -> "Namespace"
    | _ when nav.Glyph = FSharpGlyph.Field && isFunctionAt parseTree position -> "Function"
    | _ -> kindOfGlyph nav.Glyph

/// Smaller of two source positions (line, then column).
let private posMin (a: pos) (b: pos) : pos =
    if a.Line < b.Line || (a.Line = b.Line && a.Column <= b.Column) then a else b

/// Larger of two source positions (line, then column).
let private posMax (a: pos) (b: pos) : pos =
    if a.Line > b.Line || (a.Line = b.Line && a.Column >= b.Column) then a else b

/// FCS's own lexer, which finds a declaration's name among its tokens.
let private tokenizer = FSharpSourceTokenizer([], None, None, None)

/// True when `token` on `text`, at or after `fromColumn`, is the identifier `name`
/// (a backticked name's ticks stripped).
let private isName (text: string) (name: string) fromColumn (token: FSharpTokenInfo) =
    token.CharClass = FSharpTokenCharKind.Identifier
    && token.ColorClass <> FSharpTokenColorKind.InactiveCode
    && token.LeftColumn >= fromColumn
    && text.Substring(token.LeftColumn, token.RightColumn - token.LeftColumn + 1).Trim('`') = name

/// The range of `name`'s identifier token inside `range`, lexed with FCS's lexer:
/// FCS widens a type's or module's range over its doc comment and attributes, and
/// LSP's selectionRange is the name alone. None when no identifier token spells it.
let private nameRange (lines: string[]) (name: string) (range: range) =
    let rec search line fromColumn state =
        if line >= min lines.Length range.EndLine then
            None
        else
            let tokens, next = FSharpSemanticNavigation.scanLine tokenizer lines[line] state

            match tokens |> List.tryFind (isName lines[line] name fromColumn) with
            | Some token ->
                let at column = Position.mkPos (line + 1) column
                Some(Range.mkRange range.FileName (at token.LeftColumn) (at (token.RightColumn + 1)))
            | None -> search (line + 1) 0 next

    search (range.StartLine - 1) range.StartColumn FSharpTokenizerLexState.Initial

/// Build a SymbolItem from a navigation item and its already-mapped children.
/// The outer range is the union of the identifier range and the body range so
/// it always contains the selection (LSP requires selectionRange ⊆ range).
let private toItem parseTree (lines: string[]) (children: SymbolItem list) (nav: NavigationItem) : SymbolItem =
    let ident = nameRange lines nav.LogicalName nav.Range |> Option.defaultValue nav.Range
    let body = nav.BodyRange
    let outerStart = posMin ident.Start body.Start
    let outerEnd = posMax ident.End body.End
    { Name = nav.LogicalName
      Kind = kindOf parseTree ident.Start nav
      StartLine = outerStart.Line - 1
      StartCharacter = outerStart.Column
      EndLine = outerEnd.Line - 1
      EndCharacter = outerEnd.Column
      SelStartLine = ident.StartLine - 1
      SelStartCharacter = ident.StartColumn
      SelEndLine = ident.EndLine - 1
      SelEndCharacter = ident.EndColumn
      Children = children }

/// Map one top-level declaration (and its nested members) to a SymbolItem tree.
let private toTopLevel parseTree lines (decl: NavigationTopLevelDeclaration) : SymbolItem =
    let children = decl.Nested |> Array.map (toItem parseTree lines []) |> Array.toList
    toItem parseTree lines children decl.Declaration

/// The parsing options of the project that compiles the file — its defines decide
/// which `#if` branch outlines — or the defaults when no project is loaded.
let private parsingOptions (state: FSharpWorkspace.FSharpWorkspaceState) (filePath: string) =
    match FSharpWorkspace.optionsFor state filePath with
    | Some opts -> fst (state.Checker.GetParsingOptionsFromProjectOptions(opts))
    | None -> { FSharpParsingOptions.Default with SourceFiles = [| filePath |] }

/// Document symbols for an F# file (parse-only, project-independent). Reads
/// the live buffer through the overlay so the outline tracks unsaved edits.
/// [HOVER-FSHARP-OVERLAY]
let documentSymbols (state: FSharpWorkspace.FSharpWorkspaceState) (filePath: string) =
    task {
        try
            let source = FSharpWorkspace.readSource state filePath
            let sourceText = SourceText.ofString source
            let options = parsingOptions state filePath
            let! parseResults = state.Checker.ParseFile(filePath, sourceText, options)
            let nav = parseResults.GetNavigationItems()
            let lines = source.Split('\n')
            return nav.Declarations |> Array.map (toTopLevel parseResults.ParseTree lines) |> Array.toList
        with ex ->
            Log.Debug(ex, "[F# DocumentSymbols] failed")
            return []
    }

/// Every file's document symbols in one request, parsed in parallel (bounded by
/// the processor count). The Solution Explorer asks for a whole solution's F#
/// files at once, before the compiler loads, so its tree never waits on one
/// round trip per file behind `workspace/open`. [PERF-PROGRESSIVE-LOAD]
let documentSymbolsOf (state: FSharpWorkspace.FSharpWorkspaceState) (filePaths: string array) (ct: System.Threading.CancellationToken) =
    task {
        let results = Array.zeroCreate<SymbolItem list> filePaths.Length
        let options = System.Threading.Tasks.ParallelOptions(MaxDegreeOfParallelism = System.Environment.ProcessorCount, CancellationToken = ct)
        do! System.Threading.Tasks.Parallel.ForEachAsync(
                seq { 0 .. filePaths.Length - 1 },
                options,
                fun index _ -> System.Threading.Tasks.ValueTask(task {
                    let! symbols = documentSymbols state filePaths[index]
                    results[index] <- symbols }))
        return Array.zip filePaths results
    }
