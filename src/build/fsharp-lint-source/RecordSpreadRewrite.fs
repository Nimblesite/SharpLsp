/// AST-based compatibility rewrites for FCS 43.13 record-spread syntax (#602).
///
/// FCS 43.13 wrapped record-definition fields in `SynFieldOrSpread`, nominal
/// record-expression fields in `SynExprRecordFieldOrSpread` (moving
/// `blockSeparator` off `SynExprRecordField`, reducing it from 5 args to 4),
/// anonymous record fields in `SynExprAnonRecordFieldOrSpread`, and renamed
/// `SynTypeDefnSimpleRepr.Record`'s `recordFields` field to
/// `recordFieldsAndSpreads`. Every replacement is parsed and formatted through
/// Fantomas's real AST and fails closed unless exact target/edit counts verify.
module LintSourceBuild.RecordSpreadRewrite

open Fantomas.FCS.Syntax
open LintSourceBuild.AstRewrite
open LintSourceBuild.SourcePaths

let private identNames (SynLongIdent(ids, _, _)) =
    ids |> List.map (fun i -> i.idText)

let private identTail (SynLongIdent(ids, _, _)) =
    ids |> List.tryLast |> Option.map (fun i -> i.idText)

let private hasIdent (name: string) (ids: Ident list) =
    ids |> List.exists (fun i -> i.idText = name)

let rec private unwrapParen (pat: SynPat) =
    match pat with
    | SynPat.Paren(inner, _) -> unwrapParen inner
    | _ -> pat

let private tuplePatArity (argPats: SynArgPats) =
    match argPats with
    | SynArgPats.Pats [ pat ] ->
        match unwrapParen pat with
        | SynPat.Tuple(_, pats, _, _) -> Some pats.Length
        | _ -> None
    | _ -> None

let private isFiveArgRecordField (pat: SynPat) =
    match unwrapParen pat with
    | SynPat.LongIdent(lid, _, _, argPats, _, _) when identTail lid = Some "SynExprRecordField" ->
        tuplePatArity argPats = Some 5
    | _ -> false

let private isSingleFiveArgRecordMatchLambda = function
    | SynExpr.MatchLambda(_, _, [ SynMatchClause(p1, None, _, _, _, _) ], _, _) -> isFiveArgRecordField p1
    | _ -> false

let rec private exprMentionsIdent (name: string) (expr: SynExpr) =
    match expr with
    | SynExpr.Ident id -> id.idText = name
    | SynExpr.LongIdent(_, SynLongIdent(ids, _, _), _, _) -> hasIdent name ids
    | SynExpr.App(_, _, f, a, _) -> exprMentionsIdent name f || exprMentionsIdent name a
    | SynExpr.Paren(inner, _, _, _) -> exprMentionsIdent name inner
    | SynExpr.Match(_, scr, clauses, _, _) ->
        exprMentionsIdent name scr || clauses |> List.exists (clauseMentionsIdent name)
    | SynExpr.MatchLambda(_, _, clauses, _, _) -> clauses |> List.exists (clauseMentionsIdent name)
    | SynExpr.Lambda(_, _, _, body, _, _, _) -> exprMentionsIdent name body
    | _ -> false

and private patMentionsIdent (name: string) (pat: SynPat) =
    match pat with
    | SynPat.Named(SynIdent(id, _), _, _, _) -> id.idText = name
    | SynPat.LongIdent(SynLongIdent(ids, _, _), _, _, argPats, _, _) ->
        hasIdent name ids || argPatsMentionIdent name argPats
    | SynPat.Paren(inner, _) -> patMentionsIdent name inner
    | SynPat.Or(l, r, _, _) -> patMentionsIdent name l || patMentionsIdent name r
    | SynPat.Tuple(_, pats, _, _) -> pats |> List.exists (patMentionsIdent name)
    | _ -> false

and private argPatsMentionIdent (name: string) (argPats: SynArgPats) =
    match argPats with
    | SynArgPats.Pats pats -> pats |> List.exists (patMentionsIdent name)
    | SynArgPats.NamePatPairs(pairs, _, _) ->
        pairs
        |> List.exists (fun (NamePatPairField(SynLongIdent(ids, _, _), _, _, p, _)) ->
            hasIdent name ids || patMentionsIdent name p)

and private clauseMentionsIdent (name: string) (SynMatchClause(pat, _, body, _, _, _)) =
    patMentionsIdent name pat || exprMentionsIdent name body

let private replaceWith (state: WalkState) (snippet: string) : SynExpr option =
    state.Targets <- state.Targets + 1
    if state.Failure.IsSome then None
    else
        match parseExpr snippet with
        | Ok replacement ->
            state.Edits <- state.Edits + 1
            Some replacement
        | Error failure ->
            state.Failure <- Some failure
            None

let private countIf (predicate: SynExpr -> bool) (state: WalkState) (expr: SynExpr) : SynExpr option =
    if predicate expr then state.Targets <- state.Targets + 1
    None

let private matchLambdaMentions (names: string list) = function
    | SynExpr.MatchLambda(_, _, clauses, _, _) ->
        clauses |> List.exists (fun c -> names |> List.exists (fun n -> clauseMentionsIdent n c))
    | _ -> false

// --- 1. Framework/Ast.fs ----------------------------------------------------

let private astRecordBodySnippet =
    "List.revIter (function | SynFieldOrSpread.Field field -> add (Field field) | SynFieldOrSpread.Spread (SynTypeSpread (_, ty, _)) -> add (Type ty)) fields"

let private isAstRecordClause (SynMatchClause(pat, _, _, _, _, _)) =
    match unwrapParen pat with
    | SynPat.LongIdent(lid, _, _, _, _, _) -> identNames lid = [ "SynTypeDefnSimpleRepr"; "Record" ]
    | _ -> false

let private astRewriteHook (state: WalkState) (expr: SynExpr) : SynExpr option =
    match expr with
    | SynExpr.Match(dp, scr, clauses, range, trivia) when List.exists isAstRecordClause clauses ->
        let mutable hit = false
        let updated =
            clauses
            |> List.map (fun clause ->
                match clause with
                | SynMatchClause(pat, whenOpt, body, r, cdp, ct) when isAstRecordClause clause && exprMentionsIdent "revIter" body ->
                    hit <- true
                    match replaceWith state astRecordBodySnippet with
                    | Some newBody -> SynMatchClause(pat, whenOpt, newBody, r, cdp, ct)
                    | None -> clause
                | _ -> clause)
        if hit then Some(SynExpr.Match(dp, scr, updated, range, trivia)) else None
    | _ -> None

let private astVerifyHook =
    countIf (function
        | SynExpr.Match(_, _, clauses, _, _) ->
            clauses
            |> List.exists (fun (SynMatchClause(_, _, body, _, _, _) as c) ->
                isAstRecordClause c && exprMentionsIdent "SynFieldOrSpread" body)
        | _ -> false)

// --- 2. Framework/AbstractSyntaxArray.fs ------------------------------------

let private asaHashSnippet =
    "function | SynExprRecordFieldOrSpread.Field(SynExprRecordField.SynExprRecordField((ident, _), _, Some(_), _), _) -> getIdentHash (ident.LongIdent |> List.map (fun each -> each.idText)) | _ -> 0"

let private asaFieldsSnippet =
    "function | SynExprRecordFieldOrSpread.Field(SynExprRecordField.SynExprRecordField((_, _), _, maybeExpr, _), _) -> maybeExpr | SynExprRecordFieldOrSpread.Spread(SynExprSpread(_, expr, _), _) -> Some expr"

let private asaRewriteHook (state: WalkState) (expr: SynExpr) : SynExpr option =
    match expr with
    | SynExpr.MatchLambda(_, _, [ SynMatchClause(p1, None, _, _, _, _); SynMatchClause(SynPat.Wild _, None, _, _, _, _) ], _, _)
        when isFiveArgRecordField p1 ->
        replaceWith state asaHashSnippet
    | e when isSingleFiveArgRecordMatchLambda e -> replaceWith state asaFieldsSnippet
    | _ -> None

let private asaVerifyHook = countIf (matchLambdaMentions [ "SynExprRecordFieldOrSpread" ])

// --- 3. Rules/Conventions/FavourStaticEmptyFields.fs ------------------------

let private favourAnonSnippet =
    "function | SynExprAnonRecordFieldOrSpread.Field(SynExprAnonRecordField(_, _, expr, _), _) -> expr | SynExprAnonRecordFieldOrSpread.Spread(SynExprSpread(_, expr, _), _) -> expr"

let private favourRecordSnippet =
    "function | SynExprRecordFieldOrSpread.Field(SynExprRecordField(_, _, expr, _), _) -> expr | SynExprRecordFieldOrSpread.Spread(SynExprSpread(_, expr, _), _) -> Some expr"

let private isAnonFieldTupleLambda (parsedData: (SynPat list * SynExpr) option) =
    match parsedData with
    | Some([ pat ], SynExpr.Ident bodyId) when bodyId.idText = "expr" ->
        match unwrapParen pat with
        | SynPat.Tuple(_, [ SynPat.Wild _; SynPat.Wild _; SynPat.Named(SynIdent(id, _), _, _, _) ], _, _) ->
            id.idText = "expr"
        | _ -> false
    | _ -> false

let private favourRewriteHook (state: WalkState) (expr: SynExpr) : SynExpr option =
    match expr with
    | SynExpr.Lambda(_, _, _, _, parsedData, _, _) when isAnonFieldTupleLambda parsedData ->
        replaceWith state favourAnonSnippet
    | e when isSingleFiveArgRecordMatchLambda e -> replaceWith state favourRecordSnippet
    | _ -> None

let private favourVerifyHook =
    countIf (matchLambdaMentions [ "SynExprAnonRecordFieldOrSpread"; "SynExprRecordFieldOrSpread" ])

// --- 4. Rules/Conventions/Naming/RecordFieldNames.fs ------------------------

let private recordFieldNamesSnippet =
    """match args.AstNode with
| AstNode.TypeSimpleRepresentation (SynTypeDefnSimpleRepr.Record (recordFieldsAndSpreads = recordFields)) ->
    recordFields
    |> List.choose (function
        | SynFieldOrSpread.Field (SynField (idOpt = idOpt)) ->
            Option.map (fun (identifier: Ident) -> (identifier, identifier.idText, None)) idOpt
        | SynFieldOrSpread.Spread _ -> None)
    |> List.toArray
| _ -> Array.empty"""

let private recordFieldNamesRewriteHook (state: WalkState) (expr: SynExpr) : SynExpr option =
    match expr with
    | SynExpr.Match(_, scr, clauses, _, _)
        when exprMentionsIdent "AstNode" scr && clauses |> List.exists (clauseMentionsIdent "recordFields") ->
        replaceWith state recordFieldNamesSnippet
    | _ -> None

let private recordFieldNamesVerifyHook =
    countIf (function
        | SynExpr.Match(_, _, clauses, _, _) ->
            clauses
            |> List.exists (fun c ->
                clauseMentionsIdent "recordFieldsAndSpreads" c
                && clauseMentionsIdent "SynFieldOrSpread" c)
        | _ -> false)

// --- 5. Rules/Formatting/Typography/Indentation.fs --------------------------

let private indentCollectSnippet =
    """fun currentAcc fieldOrSpread ->
    match fieldOrSpread with
    | SynExprRecordFieldOrSpread.Field(SynExprRecordField(_, _, Some expr, _), _) ->
        collectRecordFieldsInner currentAcc expr
    | SynExprRecordFieldOrSpread.Spread(SynExprSpread(_, expr, _), _) ->
        collectRecordFieldsInner currentAcc expr
    | SynExprRecordFieldOrSpread.Field(SynExprRecordField(_, _, None, _), _) -> currentAcc"""

let private indentDefnSnippet =
    "function | SynFieldOrSpread.Field(SynField(_, _, _, _, _, _, _, range, _)) -> range | SynFieldOrSpread.Spread(SynTypeSpread(_, _, range)) -> range"

let private indentExprSnippet =
    "function | SynExprRecordFieldOrSpread.Field(SynExprRecordField((fieldName, _), _, _, _), _) -> fieldName.Range | SynExprRecordFieldOrSpread.Spread(SynExprSpread(_, _, range), _) -> range"

let private isSynFieldPat (pat: SynPat) =
    match unwrapParen pat with
    | SynPat.LongIdent(lid, _, _, _, _, _) -> identTail lid = Some "SynField"
    | _ -> false

let private indentRewriteHook (state: WalkState) (expr: SynExpr) : SynExpr option =
    match expr with
    | SynExpr.Lambda(_, _, _, _, Some([ SynPat.Named(SynIdent(acc, _), _, _, _); fieldPat ], _), _, _)
        when acc.idText = "currentAcc" && isFiveArgRecordField fieldPat ->
        replaceWith state indentCollectSnippet
    | SynExpr.Lambda(_, _, _, _, Some([ fieldPat ], parsedBody), _, _)
        when isSynFieldPat fieldPat && exprMentionsIdent "range" parsedBody ->
        replaceWith state indentDefnSnippet
    | SynExpr.Lambda(_, _, _, _, Some([ fieldPat ], _), _, _)
        when isFiveArgRecordField fieldPat ->
        replaceWith state indentExprSnippet
    | _ -> None

let private isIndentCollectLambda = function
    | SynExpr.Lambda(_, _, _, _, Some([ SynPat.Named(SynIdent(acc, _), _, _, _); _ ], body), _, _) ->
        acc.idText = "currentAcc" && exprMentionsIdent "SynExprRecordFieldOrSpread" body
    | _ -> false

let private indentVerifyHook =
    countIf (fun expr ->
        isIndentCollectLambda expr
        || matchLambdaMentions [ "SynFieldOrSpread"; "SynExprRecordFieldOrSpread" ] expr)

// --- Top-level driver -------------------------------------------------------

let private specs destination =
    [| astPath destination, astRewriteHook, astVerifyHook, 1, 1
       abstractSyntaxArrayPath destination, asaRewriteHook, asaVerifyHook, 2, 2
       favourStaticEmptyFieldsPath destination, favourRewriteHook, favourVerifyHook, 2, 2
       recordFieldNamesPath destination, recordFieldNamesRewriteHook, recordFieldNamesVerifyHook, 1, 1
       indentationPath destination, indentRewriteHook, indentVerifyHook, 3, 3 |]

/// Apply all five FCS 43.13 record-spread AST rewrites in parallel; fails closed on any mismatch.
let rewriteRecordSpreads (destination: string) : Result<int, PrepError> =
    specs destination
    |> Array.Parallel.map (fun (path, hook, verify, targets, edits) ->
        rewriteFileWith false hook verify targets edits path
        |> Result.map (fun () -> edits))
    |> Array.fold
        (fun acc item ->
            match acc, item with
            | Error e, _
            | _, Error e -> Error e
            | Ok total, Ok count -> Ok(total + count))
        (Ok 0)
