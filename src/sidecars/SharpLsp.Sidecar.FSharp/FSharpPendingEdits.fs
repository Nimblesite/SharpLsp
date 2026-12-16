/// The edits behind the code actions last offered, held until one is resolved.
module SharpLsp.Sidecar.FSharp.FSharpPendingEdits

open System.Collections.Immutable
open SharpLsp.Sidecar.Common

[<NoComparison; NoEquality>]
type TextEdit =
    { StartLine: int
      StartCharacter: int
      EndLine: int
      EndCharacter: int
      NewText: string }

[<NoComparison; NoEquality>]
type DocumentEdit =
    { FilePath: string
      Edits: TextEdit list }

[<NoComparison; NoEquality>]
type WorkspaceEdit =
    { DocumentChanges: DocumentEdit list }

/// Maximum unresolved code-action edits retained in memory (#713).
[<Literal>]
let internal MaxPendingEdits = 256

/// The edits still resolvable, by action id, and the id given last. Part of the sidecar's
/// root. [SHARPLSP-ARCHITECTURE-STATE]
type PendingEdits() =
    member val internal Edits = Signal(ImmutableDictionary<int, WorkspaceEdit>.Empty)
    member val internal LastId = Signal 0

/// Hold `edit` under an id of its own, in place of the oldest one past the limit.
let internal hold (pending: PendingEdits) (edit: WorkspaceEdit) =
    let id = pending.LastId.Update(fun last -> last + 1)
    pending.Edits.Update(fun held -> held.SetItem(id, edit).Remove(id - MaxPendingEdits)) |> ignore
    id

/// The edit held under `id`, handed over once.
let take (pending: PendingEdits) (id: int) : WorkspaceEdit option =
    let mutable taken = None

    pending.Edits.Update(fun held ->
        taken <-
            match held.TryGetValue id with
            | true, edit -> Some edit
            | _ -> None

        held.Remove id)
    |> ignore

    taken
