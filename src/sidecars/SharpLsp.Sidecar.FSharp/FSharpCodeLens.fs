/// Reference-count portion of [SHARPLSP-FEATURES-CODE-LENS]: an FCS-backed
/// "N references" lens above every top-level definition.
module SharpLsp.Sidecar.FSharp.FSharpCodeLens

open FSharp.Compiler.CodeAnalysis
open FSharp.Compiler.Symbols
open System.Threading
open Serilog

/// A code lens in the sidecar's neutral domain shape (mirror of CodeLensResult).
type CodeLensEntry =
    { Line: int
      Character: int
      Title: string }

/// Pluralize the reference count exactly as the C# CodeLensResolver does.
let private formatTitle (count: int) : string =
    match count with
    | 0 -> "0 references"
    | 1 -> "1 reference"
    | n -> $"{n} references"

/// Whether a definition symbol use deserves a reference-count lens: types and
/// modules (not namespaces) and module-level values/functions/members.
let private isLensable (su: FSharpSymbolUse) : bool =
    su.IsFromDefinition
    && (match su.Symbol with
        | :? FSharpEntity as ent -> not ent.IsNamespace
        | :? FSharpMemberOrFunctionOrValue as mfv -> mfv.IsModuleValueOrMember
        | _ -> false)

let private groupDefinitions (definitions: FSharpSymbolUse[]) =
    definitions
    |> Array.filter (fun su ->
        let anchor = su.Range
        anchor.FileName <> "")
    |> Array.groupBy (fun su ->
        let anchor = su.Range
        (anchor.StartLine, anchor.StartColumn))

/// References to one definition symbol in every project, excluding the definition
/// itself: a use in one project of a symbol from another counts there. The count is
/// synchronous, so it observes cancellation before each symbol and inside each scan:
/// a lens preempted mid-count stops there instead of finishing it (#504).
let private referenceCount (projects: FSharpCheckProjectResults list) (ct: CancellationToken) (symbol: FSharpSymbol) : int =
    ct.ThrowIfCancellationRequested()
    projects
    |> List.sumBy (fun project ->
        project.GetUsesOfSymbol(symbol, cancellationToken = ct)
        |> Array.filter (fun u -> not u.IsFromDefinition)
        |> Array.length)

/// One lens per ANCHOR, summing the counts of every definition that shares it.
///
/// `type Greeter(greeting: string)` is two definitions at one range — the
/// entity and its primary constructor — and emitting a lens for each stacked
/// "0 references | 1 reference" above a single declaration. Summing them is
/// what Roslyn's count for a class already is: uses of the name and
/// constructions of it, together.
let internal lensesByAnchor (projects: FSharpCheckProjectResults list) (ct: CancellationToken) (definitions: FSharpSymbolUse[]) =
    groupDefinitions definitions
    |> Array.map (fun ((line, column), group) ->
        { Line = line - 1
          Character = column
          Title = group |> Array.sumBy (fun su -> referenceCount projects ct su.Symbol) |> formatTitle })
    |> Array.toList

/// Count uses of `symbol` in the declaring project (fresh) plus in-memory readers
/// queried via cached background key stores (`canInvalidateProject = false`, #314).
let private referenceCountWithReaders
    (state: FSharpWorkspace.FSharpWorkspaceState)
    (ownProjects: FSharpCheckProjectResults list)
    (readers: FSharpProjectOptions list)
    (ct: CancellationToken)
    (symbol: FSharpSymbol)
    =
    task {
        ct.ThrowIfCancellationRequested()
        let ownUses = ownProjects |> List.collect (fun p -> p.GetUsesOfSymbol(symbol, cancellationToken = ct) |> List.ofArray)
        let ownKeys = ownUses |> Seq.map (fun u -> FSharpReferences.sourceRangeKey u.Range) |> Set.ofSeq
        let ownCount = ownUses |> List.filter (fun u -> not u.IsFromDefinition) |> List.length
        let! readerRanges = FSharpReferences.findReaderRanges state readers symbol ct
        let readerCount = readerRanges |> Array.filter (fun r -> not (ownKeys.Contains(FSharpReferences.sourceRangeKey r))) |> Array.length
        return ownCount + readerCount
    }

let private lensesWithReaders state ownProjects readers ct definitions =
    task {
        let entries = ResizeArray<CodeLensEntry>()
        for (line, column), group in groupDefinitions definitions do
            let mutable total = 0
            for su in group do
                let! count = referenceCountWithReaders state ownProjects readers ct su.Symbol
                total <- total + count
            entries.Add { Line = line - 1; Character = column; Title = formatTitle total }
        return List.ofSeq entries
    }

/// Compiler checks retain the editor request's lifetime across the entire query scope.
/// Declaring project checks fresh; readers answer via background references (#314).
let private checkLenses state filePath ct =
    task {
        let! fileCheck = FSharpWorkspace.checkFileWithCancellation state filePath ct
        match fileCheck with
        | None -> return []
        | Some(checkResults, _source) ->
            let declaring, readers =
                match FSharpWorkspace.queryScope state filePath with
                | head :: tail -> [ head ], tail
                | [] -> [], []
            let! ownProjects = FSharpWorkspace.checkAllWithCancellation state declaring ct
            ct.ThrowIfCancellationRequested()
            let definitions =
                checkResults.GetAllUsesOfAllSymbolsInFile(ct)
                |> Seq.filter isLensable
                |> Seq.toArray
            return! lensesWithReaders state ownProjects readers ct definitions
    }

/// Cancellation remains a failed request, never a successful empty lens list.
let getCodeLensesWithCancellation state filePath (ct: CancellationToken) =
    task {
        try
            return! checkLenses state filePath ct
        with ex when not ct.IsCancellationRequested ->
            Log.Debug(ex, "[F# CodeLens] failed")
            return []
    }

/// Get reference-count lenses for every top-level definition in a file.
let getCodeLenses state filePath =
    getCodeLensesWithCancellation state filePath CancellationToken.None
