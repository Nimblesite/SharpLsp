/// AST-based compatibility rewrite of the upstream NamingHelper.fs.
///
/// The current FSharp.Compiler.Service exposes FSharpType.BasicQualifiedName as
/// a string option, while the pinned upstream source matches it against bare
/// strings. This module parses the file with Fantomas (Fantomas.FCS AST),
/// wraps exactly the two non-wildcard patterns of the single target
/// `match fSharpType.BasicQualifiedName with ...` in `Some`, and re-formats
/// the file with Fantomas. No string/regex/source-string rewriting happens.
///
/// Everything fails closed: exactly one target match and exactly two wrapped
/// patterns are required, the wild clause must remain untouched, and the
/// formatted output is re-parsed and re-verified before it is accepted.
module LintSourceBuild.AstRewrite

open System
open System.IO
open Fantomas.Core
open Fantomas.FCS.Syntax
open Fantomas.FCS.Text
open LintSourceBuild.SourcePaths

let private asyncName = "Microsoft.FSharp.Control.FSharpAsync`1"
let private taskPrefix = "System.Threading.Tasks.Task"
let private scrutineeVar = "fSharpType"
let private scrutineeProp = "BasicQualifiedName"
let private guardMethod = "StartsWith"

// --- shape recognizers ------------------------------------------------------

let private lastIdentText (li: Ident list) : string option =
    li |> List.tryLast |> Option.map (fun i -> i.idText)

/// True for the identifier chain `a.b` used as the scrutinee: FCS parses a
/// simple dotted access as SynExpr.LongIdent [a; b]; DotGet appears when the
/// left side is a non-identifier expression. Both shapes are accepted, with
/// exact two-identifier chains only.
let private isTwoIdentAccess (left: string) (right: string) (idents: Ident list) : bool =
    match idents with
    | [first; second] -> first.idText = left && second.idText = right
    | _ -> false

let private isMemberAccess receiver memberName (e: SynExpr) =
    match e with
    | SynExpr.LongIdent(_, SynLongIdent(li, _, _), _, _) when
        isTwoIdentAccess receiver memberName li -> true
    | SynExpr.DotGet(SynExpr.Ident id, _, SynLongIdent(li, _, _), _) when
        id.idText = receiver && lastIdentText li = Some memberName -> true
    | _ -> false

let private (|TargetScrutinee|_|) expression =
    if isMemberAccess scrutineeVar scrutineeProp expression then Some () else None

/// `name.StartsWith "System.Threading.Tasks.Task..."` guard expression.
let private (|StartsWithGuard|_|) (patName: string) (e: SynExpr) =
    match e with
    | SynExpr.App(_, _, funcExpr, SynExpr.Const(SynConst.String(s, _, _), _), _) when
        isMemberAccess patName guardMethod funcExpr && s.StartsWith(taskPrefix, StringComparison.Ordinal) ->
        Some()
    | _ -> None

type private ClauseKind =
    | AsyncStringClause
    | NamedWithStartsWithGuard
    | WildClause
    | OtherClause

let private isStartsWithGuardOn (patName: string) (g: SynExpr) : bool =
    match g with
    | StartsWithGuard patName -> true
    | _ -> false

let private classifyClause (c: SynMatchClause) : ClauseKind =
    match c with
    | SynMatchClause(SynPat.Const(SynConst.String(s, _, _), _), None, _, _, _, _) when s = asyncName ->
        AsyncStringClause
    | SynMatchClause(SynPat.Named(SynIdent(id, _), false, None, _), Some g, _, _, _, _) when
        isStartsWithGuardOn id.idText g ->
        NamedWithStartsWithGuard
    | SynMatchClause(SynPat.Wild _, None, _, _, _, _) -> WildClause
    | _ -> OtherClause

// --- the rewrite itself -----------------------------------------------------

let private wrapInSome (p: SynPat) : SynPat =
    let someLongIdent = SynLongIdent([ Ident("Some", Range.range0) ], [], [])
    SynPat.LongIdent(someLongIdent, None, None, SynArgPats.Pats [ p ], None, Range.range0)

let private wrapClause (c: SynMatchClause) : SynMatchClause =
    match c with
    | SynMatchClause(p, w, b, m, dp, trivia) -> SynMatchClause(wrapInSome p, w, b, m, dp, trivia)

/// Wrap the two non-wildcard clause patterns in Some; the wild clause is
/// passed through unchanged. Any other clause shape fails closed.
let private wrapClauses (clauses: SynMatchClause list) : Result<SynMatchClause list, PrepError> =
    match clauses |> List.map classifyClause with
    | [ AsyncStringClause; NamedWithStartsWithGuard; WildClause ] ->
        Ok [ wrapClause clauses.[0]; wrapClause clauses.[1]; clauses.[2] ]
    | shapes ->
        let described = shapes |> List.map string |> String.concat "; "
        Error(err "unexpected-match-shape" ("target match clause shape changed: " + described))

// --- generic guarded AST traversal ------------------------------------------
// Rebuilds only Fantomas.FCS.Syntax / SyntaxTrivia unions, F# lists, options,
// tuples and arrays. Everything else (ranges, strings, Ident objects, trivia
// record classes, ...) is an opaque leaf, so unrelated compiler data can
// never be rewired. A rewritten node's children are not revisited, so the
// transform cannot loop or double-apply.

open Microsoft.FSharp.Reflection

type internal WalkState =
    { mutable Targets: int
      mutable Edits: int
      mutable Failure: PrepError option }

/// Hook invoked at every SynExpr node; Some e replaces the node wholesale.
type internal ExprHook = WalkState -> SynExpr -> SynExpr option

let private rewritableNamespace (t: Type) =
    t.Namespace = "Fantomas.FCS.Syntax" || t.Namespace = "Fantomas.FCS.SyntaxTrivia"

let private hasGenericDefinition expected (actual: Type) =
    actual.IsGenericType && actual.GetGenericTypeDefinition() = expected

let rec private walkList hook state (x: obj) : objnull =
    let t = x.GetType()
    let cases = FSharpType.GetUnionCases(t, true)
    let rec loop items =
        match items with
        | [] -> FSharpValue.MakeUnion(cases.[0], [||], true)
        | h :: rest -> FSharpValue.MakeUnion(cases.[1], [| walk hook state h; box (loop rest) |], true)
    let rec toList o acc =
        let _, f = FSharpValue.GetUnionFields(o, t, true)
        if f.Length = 0 then List.rev acc else toList f.[1] (f.[0] :: acc)
    box (loop (toList x []))

and private walkOption hook state (x: obj) : objnull =
    let t = x.GetType()
    let _, fields = FSharpValue.GetUnionFields(x, t, true)
    if fields.Length = 0 then x
    else FSharpValue.MakeUnion((FSharpType.GetUnionCases(t, true)).[1], [| walk hook state fields.[0] |], true)

and private walkUnion hook state t (x: obj) : objnull =
    let case, fields = FSharpValue.GetUnionFields(x, t, true)
    FSharpValue.MakeUnion(case, fields |> Array.map (walk hook state), true)

and private walkRecord hook state t (x: obj) : objnull =
    FSharpValue.MakeRecord(t, FSharpValue.GetRecordFields(x, true) |> Array.map (walk hook state), true)

and private walkExpr hook state (expr: SynExpr) : SynExpr =
    match walk hook state (box expr) with
    | :? SynExpr as updated -> updated
    | _ -> expr

and [<TailCall>] private walk hook state (x: objnull) : objnull =
    // Fantomas.FCS union values expose their per-case nested class through
    // GetType(), so SynExpr nodes must be detected with a type test, not
    // type equality.
    match x with
    | null -> null
    | :? SynExpr as e ->
        match hook state e with
        | Some rewritten -> box rewritten
        | None ->
            match e with
            | SynExpr.Lambda(fromMethod, inLambdaSeq, args, body, Some(pats, parsedBody), range, trivia) ->
                // Fantomas stores both the desugared `body` and the source-level `parsedData`.
                // Count matches once on `parsedBody`, and mirror rewrites into `body` with a scratch state.
                let newParsedBody = walkExpr hook state parsedBody
                let scratch = { Targets = 0; Edits = 0; Failure = None }
                let newBody = walkExpr hook scratch body
                if state.Failure.IsNone && scratch.Failure.IsSome then state.Failure <- scratch.Failure
                box (SynExpr.Lambda(fromMethod, inLambdaSeq, args, newBody, Some(pats, newParsedBody), range, trivia))
            | _ -> walkUnion hook state (e.GetType()) e
    | value -> walkOther hook state value

and private walkOther hook state (x: obj) : objnull =
    let t = x.GetType()
    if FSharpType.IsTuple(t) then
        FSharpValue.MakeTuple(FSharpValue.GetTupleFields(x) |> Array.map (walk hook state), t)
    elif hasGenericDefinition typedefof<obj list> t then walkList hook state x
    elif hasGenericDefinition typedefof<obj option> t then walkOption hook state x
    elif t.IsArray then box (Array.map (walk hook state) (x :?> objnull[]))
    elif FSharpType.IsUnion(t, true) && rewritableNamespace t then walkUnion hook state t x
    elif FSharpType.IsRecord(t, true) && t.Namespace = "Fantomas.FCS.Syntax" then walkRecord hook state t x
    else x

// --- hooks -------------------------------------------------------------------

/// Rewrite hook: transforms the single target Match and records counters.
let private rewriteHook (state: WalkState) (e: SynExpr) : SynExpr option =
    match e with
    | SynExpr.Match(dp, (TargetScrutinee as scrutinee), clauses, m, trivia) ->
        state.Targets <- state.Targets + 1
        if state.Failure.IsNone then
            match wrapClauses clauses with
            | Ok wrapped ->
                state.Edits <- state.Edits + 2
                Some(SynExpr.Match(dp, scrutinee, wrapped, m, trivia))
            | Error failure ->
                state.Failure <- Some failure
                None
        else None
    | _ -> None

let private isSomeWrapped (p: SynPat) : bool =
    match p with
    | SynPat.LongIdent(SynLongIdent([ id ], _, _), _, _, SynArgPats.Pats _, _, _) -> id.idText = "Some"
    | _ -> false

/// A verified target: one BasicQualifiedName match whose first two clause
/// patterns are Some-wrapped and whose third clause is still a wild pattern.
let private isVerifiedTarget (e: SynExpr) : bool =
    match e with
    | SynExpr.Match(_, TargetScrutinee, clauses, _, _) ->
        match clauses with
        | [ SynMatchClause(p1, _, _, _, _, _)
            SynMatchClause(p2, _, _, _, _, _)
            SynMatchClause(SynPat.Wild _, _, _, _, _, _) ] ->
            isSomeWrapped p1 && isSomeWrapped p2
        | _ -> false
    | _ -> false

/// Verify hook: counts verified targets, never rewrites.
let private verifyHook (state: WalkState) (e: SynExpr) : SynExpr option =
    if isVerifiedTarget e then state.Targets <- state.Targets + 1
    None

// --- top level ---------------------------------------------------------------

let private parse (source: string) : Result<ParsedInput, PrepError> =
    try
        // The source builder is a console program: it parses one file and exits.
        // fsharplint:disable-next-line NoAsyncRunSynchronouslyInLibrary
        match CodeFormatter.ParseAsync(false, source) |> Async.RunSynchronously with
        | [||] -> Error(err "parse-failed" "parser returned no input")
        | results -> Ok(fst results.[0])
    with e ->
        Error(err "parse-failed" ("failed to parse file: " + e.Message))

let private format fileName preserveSource (ast: ParsedInput) (source: string) : Result<string, PrepError> =
    try
        let work =
            if preserveSource then CodeFormatter.FormatASTAsync(ast, source)
            else CodeFormatter.FormatASTAsync(ast)
        // The source builder is a console program: it formats one file and exits.
        // fsharplint:disable-next-line NoAsyncRunSynchronouslyInLibrary
        let formatted = work |> Async.RunSynchronously
        Ok formatted
    with e ->
        Error(err "format-failed" (sprintf "%s: AST formatting failed: %s" fileName e.Message))

let private transform fileName hook expectedTargets expectedEdits (ast: ParsedInput) : Result<ParsedInput, PrepError> =
    let state = { Targets = 0; Edits = 0; Failure = None }
    let result = walk hook state (box ast)
    match state.Failure with
    | Some failure -> Error failure
    | None when state.Targets <> expectedTargets ->
        Error(err "target-count" (sprintf "%s: expected exactly %d target(s), found %d" fileName expectedTargets state.Targets))
    | None when state.Edits <> expectedEdits ->
        Error(err "edit-count" (sprintf "%s: expected %d AST edits, found %d" fileName expectedEdits state.Edits))
    | None ->
        match result with
        | :? ParsedInput as parsed -> Ok parsed
        | _ -> Error(err "invalid-ast" "The rewritten tree is not a parsed F# input.")

let private verify fileName hook expectedTargets (formatted: string) : Result<unit, PrepError> =
    parse formatted
    |> Result.bind (fun reAst ->
        let state = { Targets = 0; Edits = 0; Failure = None }
        walk hook state (box reAst) |> ignore
        if state.Targets = expectedTargets then Ok()
        else Error(err "verify-failed" (sprintf "%s: expected %d verified target(s) after rewrite, found %d" fileName expectedTargets state.Targets)))

/// Parse a standalone F# expression snippet into a real Fantomas SynExpr node.
let internal parseExpr (snippet: string) : Result<SynExpr, PrepError> =
    let indented =
        snippet.Replace("\r\n", "\n").Split('\n')
        |> Array.map (fun line -> "    " + line)
        |> String.concat "\n"
    parse ("let _ =\n" + indented + "\n")
    |> Result.bind (fun ast ->
        match ast with
        | ParsedInput.ImplFile(ParsedImplFileInput(contents = [ SynModuleOrNamespace(decls = [ SynModuleDecl.Let(_, [ SynBinding(expr = expr) ], _, _) ]) ])) ->
            Ok expr
        | _ -> Error(err "snippet-parse-failed" "snippet did not parse to a single expression"))

/// Rewrite the file in place; fails closed on any deviation.
let internal rewriteFileWith preserveSource hook verification expectedTargets expectedEdits (path: string) =
    try
        let fileName = archiveName path
        let source = File.ReadAllText(path)
        parse source
        |> Result.bind (transform fileName hook expectedTargets expectedEdits)
        |> Result.bind (fun rewritten -> format fileName preserveSource rewritten source)
        |> Result.bind (fun formatted -> verify fileName verification expectedTargets formatted |> Result.map (fun () -> formatted))
        |> Result.map (fun formatted -> File.WriteAllText(path, formatted))
    with error -> Error(err "rewrite-failed" (error.GetType().Name))

let rewriteFile path = rewriteFileWith true rewriteHook verifyHook 1 2 path

/// Only the cleanup match calls Clear; the rule's other stack match returns the stack.
let private clearsStack = function
    | SynExpr.App(_, _, SynExpr.LongIdent(_, SynLongIdent([_; methodName], _, _), _, _), SynExpr.Const(SynConst.Unit, _), _) ->
        methodName.idText = "Clear"
    | _ -> false

/// A completed run must release the threshold captured by its binding stack (#469).
let private resetHook state = function
    | SynExpr.Match(_, SynExpr.Ident stack,
        [SynMatchClause(_, None, clear, _, _, _); SynMatchClause(_, None, SynExpr.Const(SynConst.Unit, _), _, _, _)], range, _)
        when stack.idText = "bindingStackOpt" && clearsStack clear ->
        state.Targets <- state.Targets + 1
        state.Edits <- state.Edits + 1
        let target = SynLongIdent([Ident("bindingStackOpt", Range.range0)], [], [])
        Some(SynExpr.LongIdentSet(target, SynExpr.Ident(Ident("None", Range.range0)), range))
    | _ -> None

let private isNone = function
    | SynExpr.Ident name -> name.idText = "None"
    | SynExpr.LongIdent(_, SynLongIdent([name], _, _), _, _) -> name.idText = "None"
    | _ -> false

let private resetVerified state = function
    | SynExpr.LongIdentSet(SynLongIdent([name], _, _), value, _) when name.idText = "bindingStackOpt" && isNone value ->
        state.Targets <- state.Targets + 1
        None
    | _ -> None

let rewriteRuleState path = rewriteFileWith true resetHook resetVerified 1 1 path
