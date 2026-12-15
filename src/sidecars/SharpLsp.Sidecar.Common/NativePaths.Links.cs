namespace SharpLsp.Sidecar.Common;

/// <summary>One-off identity questions. Asking about many paths takes a <see cref="PathIdentity"/>.</summary>
public static partial class NativePaths
{
    /// <summary>A new comparer for a path-keyed collection, which then owns its memo.</summary>
    public static PathIdentity Comparer => new();

    /// <summary>
    /// Path spellings by the case rule, links untouched: for ordering output and comparing
    /// names, never for identity.
    /// </summary>
    public static StringComparer SpellingComparer { get; } =
        StringComparer.FromComparison(Comparison);

    /// <inheritdoc cref="PathIdentity.WithLinksResolved"/>
    public static string WithLinksResolved(string path)
    {
        return Comparer.WithLinksResolved(path);
    }

    /// <inheritdoc cref="PathIdentity.IdentityOf"/>
    public static string IdentityOf(string path)
    {
        return Comparer.IdentityOf(path);
    }

    /// <inheritdoc cref="PathIdentity.AreEqual"/>
    public static bool AreEqual(string? left, string? right)
    {
        return string.Equals(left, right, StringComparison.Ordinal)
            ? left is not null
            : Comparer.AreEqual(left, right);
    }
}
