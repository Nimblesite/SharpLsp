using System.Collections.Immutable;

namespace SharpLsp.Sidecar.Common;

/// <summary>A list the editor was given.</summary>
/// <param name="First">The number of its first item; the others follow it.</param>
/// <param name="Count">How many items it has.</param>
/// <param name="Value">What a choice from it is answered from.</param>
public sealed record OfferedList<T>(long First, int Count, T Value);

/// <summary>
/// The newest lists the editor may still choose from. Items are numbered on from one list to
/// the next, so a number the editor sends back names one item of one list, and a choice that
/// arrives after later lists is still answered from its own or, once that is gone, not at all.
/// Proved in <c>SharpLsp.Sidecar.Common.lean</c> (<c>Offers</c>).
/// Implements [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN].
/// </summary>
/// <param name="Next">The number the next list starts at.</param>
/// <param name="Newest">The lists held, oldest first.</param>
public sealed record OfferedLists<T>(long Next, ImmutableArray<OfferedList<T>> Newest)
{
    /// <summary>How many lists are held; each keeps its document alive. [SIDECAR-PROCESS-MEMORY]</summary>
    public const int Kept = 4;

    /// <summary>The list that has the item <paramref name="number"/>; null when none held does.</summary>
    public OfferedList<T>? Holding(long number)
    {
        return Newest.FirstOrDefault(list =>
            list.First <= number && number < list.First + list.Count
        );
    }

    /// <summary>These lists and one more, without the oldest once there are too many.</summary>
    internal OfferedLists<T> With(int count, T value)
    {
        var lists = Newest.Add(new OfferedList<T>(Next, count, value));
        return new OfferedLists<T>(Next + count, lists[Math.Max(0, lists.Length - Kept)..]);
    }
}

/// <summary>How a list is offered.</summary>
public static class OfferedListsExtensions
{
    /// <summary>
    /// Hold <paramref name="value"/> for a list of <paramref name="count"/> items, and
    /// return the number of the first.
    /// </summary>
    public static long Offer<T>(this Signal<OfferedLists<T>> lists, int count, T value)
    {
        ArgumentNullException.ThrowIfNull(lists);
        return lists.Update(held => held.With(count, value)).Newest[^1].First;
    }
}
