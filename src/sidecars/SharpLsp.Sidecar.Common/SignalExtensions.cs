using System.Collections.Immutable;

namespace SharpLsp.Sidecar.Common;

/// <summary>The changes state needs most, each one step. [SHARPLSP-ARCHITECTURE-STATE]</summary>
public static class SignalExtensions
{
    /// <summary>Hold <paramref name="value"/> under <paramref name="key"/>, in place of any other.</summary>
    public static void Set<TKey, TValue>(
        this Signal<ImmutableDictionary<TKey, TValue>> signal,
        TKey key,
        TValue value
    )
        where TKey : notnull
    {
        _ = signal.Update(held => held.SetItem(key, value));
    }

    /// <summary>What <paramref name="key"/> holds, or else <paramref name="value"/>, held from now on.</summary>
    public static TValue GetOrAdd<TKey, TValue>(
        this Signal<ImmutableDictionary<TKey, TValue>> signal,
        TKey key,
        TValue value
    )
        where TKey : notnull
    {
        return signal.Update(held => held.ContainsKey(key) ? held : held.Add(key, value))[key];
    }

    /// <summary>Forget what <paramref name="key"/> holds, if anything.</summary>
    public static void Remove<TKey, TValue>(
        this Signal<ImmutableDictionary<TKey, TValue>> signal,
        TKey key
    )
        where TKey : notnull
    {
        _ = signal.Update(held => held.Remove(key));
    }

    /// <summary>Forget every entry, keeping how keys compare.</summary>
    public static void Clear<TKey, TValue>(this Signal<ImmutableDictionary<TKey, TValue>> signal)
        where TKey : notnull
    {
        _ = signal.Update(held => held.Clear());
    }

    /// <summary>Hold <paramref name="value"/>; false when it was held already.</summary>
    public static bool Add<T>(this Signal<ImmutableHashSet<T>> signal, T value)
    {
        var added = false;
        _ = signal.Update(held =>
        {
            added = !held.Contains(value);
            return held.Add(value);
        });
        return added;
    }

    /// <summary>Raise the flag; false when it was already up.</summary>
    public static bool TrySet(this Signal<bool> flag)
    {
        var raised = false;
        _ = flag.Update(up =>
        {
            raised = !up;
            return true;
        });
        return raised;
    }

    /// <summary>Count one more, returning the new count.</summary>
    public static long Advance(this Signal<long> signal)
    {
        return signal.Update(count => count + 1);
    }
}
