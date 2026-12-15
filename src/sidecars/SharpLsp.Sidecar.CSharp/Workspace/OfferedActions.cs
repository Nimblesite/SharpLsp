using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CodeActions;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// An offered action paired with the <see cref="Solution"/> and document it was
/// computed from, so resolving diffs against the snapshot the action mutated
/// even when unrelated projects load beside the workspace. [REFACTOR-NEVER-SILENT]
/// </summary>
internal sealed record PendingAction(
    CodeAction Action,
    Solution? OriginSolution,
    DocumentId? OriginDocumentId
);

/// <summary>The code actions an editor may still resolve, by the id each was offered under.</summary>
internal sealed record OfferedActions(int LastId, ImmutableDictionary<int, PendingAction> Pending);

/// <summary>How offers come and go. [SIDECAR-PROCESS-MEMORY]</summary>
internal static class OfferedActionsExtensions
{
    /// <summary>
    /// Keep <paramref name="action"/> resolvable under a new id, forgetting the offer
    /// <see cref="CodeActionResolver.PendingActionLimit"/> before it. Several listings run at
    /// once (the editor asks for quick fixes, refactorings and source actions together), so an
    /// offer outlives later listings until that many newer ones exist.
    /// </summary>
    public static int Offer(this Signal<OfferedActions> actions, PendingAction action)
    {
        return actions
            .Update(offered =>
            {
                var id = offered.LastId + 1;
                return new OfferedActions(
                    id,
                    offered
                        .Pending.Remove(id - CodeActionResolver.PendingActionLimit)
                        .Add(id, action)
                );
            })
            .LastId;
    }

    /// <summary>Take the offer under <paramref name="id"/>; null when it is gone.</summary>
    public static PendingAction? Take(this Signal<OfferedActions> actions, int id)
    {
        PendingAction? taken = null;
        _ = actions.Update(offered =>
        {
            taken = offered.Pending.GetValueOrDefault(id);
            return offered with { Pending = offered.Pending.Remove(id) };
        });
        return taken;
    }

    /// <summary>Put <paramref name="action"/> behind <paramref name="id"/>; false when the offer is gone.</summary>
    public static bool Retitle(this Signal<OfferedActions> actions, int id, CodeAction action)
    {
        return actions
            .Update(offered =>
                offered.Pending.TryGetValue(id, out var current)
                    ? offered with
                    {
                        Pending = offered.Pending.SetItem(id, current with { Action = action }),
                    }
                    : offered
            )
            .Pending.ContainsKey(id);
    }

    /// <summary>
    /// Drop every unresolved offer, so closures capturing earlier Roslyn
    /// <see cref="Solution"/> snapshots can be collected.
    /// </summary>
    public static void Withdraw(this Signal<OfferedActions> actions)
    {
        _ = actions.Update(offered => offered with { Pending = [] });
    }
}
