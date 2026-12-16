using System.Collections.Concurrent;

namespace SharpLsp.Sidecar.Common;

/// <summary>
/// Path identity through links: the comparer every path-keyed collection is built with.
/// Retained path strings preserve the spelling the editor opened. Each resolved segment is
/// memoized for <see cref="ResolvedLifetime"/>, so a hash or comparison is a dictionary hit
/// instead of a probe per segment, and a plain entry later replaced by a link is followed once
/// its memo expires. A directory link is memoized like any other segment, so a retargeted one,
/// and every path beneath it, is followed within that lifetime. A file link is never memoized:
/// retargeting it is observed on the next call. The memo belongs to this instance, so a
/// collection owns the one it hashes with and a sidecar's root owns the one its scans share.
/// Implements [SHARPLSP-ARCHITECTURE-PATHS] and [SHARPLSP-ARCHITECTURE-STATE].
/// </summary>
public sealed class PathIdentity : StringComparer
{
    private readonly Action<string>? _probed;

    /// <summary>An identity that remembers nothing yet.</summary>
    public PathIdentity() { }

    /// <summary>
    /// An identity that reports each disk probe, so tests can count that lookups hit the memo
    /// instead of the disk (GitHub #358) and that a missing path is asked about once.
    /// </summary>
    internal PathIdentity(Action<string> probed)
    {
        _probed = probed;
    }

    /// <summary>How long a resolved segment is trusted before the disk is asked again.</summary>
    internal static readonly TimeSpan ResolvedLifetime = TimeSpan.FromSeconds(1);

    /// <summary>The most segments kept; the memo starts over when it fills.</summary>
    private const int ResolvedCapacity = 1 << 16;

    private readonly ConcurrentDictionary<string, (string Path, long Expires)> _segments = new(
        concurrencyLevel: 1,
        capacity: 31,
        Ordinal
    );

    /// <summary>Probed case rules, per directory: whether it tells names apart by case.</summary>
    private readonly ConcurrentDictionary<string, bool> _caseSensitive = new(
        concurrencyLevel: 1,
        capacity: 31,
        Ordinal
    );

    /// <inheritdoc />
    public override int Compare(string? x, string? y)
    {
        return string.Equals(x, y, StringComparison.Ordinal)
            ? 0
            : NativePaths.SpellingComparer.Compare(Canonical(x), Canonical(y));
    }

    /// <inheritdoc />
    public override bool Equals(string? x, string? y)
    {
        return Compare(x, y) == 0;
    }

    /// <inheritdoc />
    public override int GetHashCode(string obj)
    {
        return NativePaths.SpellingComparer.GetHashCode(WithLinksResolved(obj));
    }

    /// <summary>
    /// Path identity after normalization, by the case rule. <c>null</c>
    /// (e.g. Roslyn documents without a file path) never matches.
    /// </summary>
    public bool AreEqual(string? left, string? right)
    {
        return left is not null && right is not null && Compare(left, right) == 0;
    }

    private string? Canonical(string? path)
    {
        return path is null ? null : WithLinksResolved(path);
    }

    /// <summary>
    /// <paramref name="path"/> fully qualified with every symlinked segment resolved, as editors
    /// hand out both spellings of a linked file, on Windows as well as Unix. Missing outputs
    /// keep their suffix under the resolved ancestor. Implements [SHARPLSP-ARCHITECTURE-PATHS].
    /// </summary>
    public string WithLinksResolved(string path)
    {
        return Resolve(path).Path;
    }

    /// <summary>
    /// The one identity of <paramref name="path"/>: its <see cref="NativePaths.NormalizeFullPath"/> spelling,
    /// exact in a directory that tells names apart by case and folded in one that does not. Two
    /// names differing only in case are two files in a case-sensitive directory and one elsewhere;
    /// folding everywhere dropped the second of two such files from a closure without a word. A
    /// directory that cannot be probed (the file is missing) keeps every spelling apart, so a
    /// missing file is reported, never merged. The probe is cached per directory.
    /// Implements [SHARPLSP-ARCHITECTURE-PATHS] and [SCRIPT-CLOSURE] (GitHub #190).
    /// </summary>
    public string IdentityOf(string path)
    {
        var fullPath = WithLinksResolved(path);
        return TellsCaseApart(fullPath) ? fullPath : fullPath.ToUpperInvariant();
    }

    /// <summary>Whether the directory holding <paramref name="fullPath"/> tells names apart by case; true when it cannot be probed.</summary>
    private bool TellsCaseApart(string fullPath)
    {
        var directory = NativePaths.DirectoryOf(fullPath) is { Length: > 0 } parent
            ? parent
            : fullPath;
        if (_caseSensitive.TryGetValue(directory, out var known))
        {
            return known;
        }

        var probed = NativePaths.IsCaseSensitive(fullPath);
        if (probed is { } sensitive)
        {
            _caseSensitive[directory] = sensitive;
        }

        return probed ?? true;
    }

    /// <summary>Whether the resolved <paramref name="path"/> is remembered.</summary>
    internal bool Remembers(string path)
    {
        return _segments.ContainsKey(path);
    }

    /// <summary>A resolved path, and whether its entry is known to be missing.</summary>
    private readonly record struct Resolved(string Path, bool Missing);

    /// <summary><paramref name="path"/> resolved: a memoized entry exists, any other is probed.</summary>
    private Resolved Resolve(string path)
    {
        return _segments.TryGetValue(path, out var known) && known.Expires > Environment.TickCount64
            ? new(known.Path, Missing: false)
            : Probe(path);
    }

    /// <summary>
    /// Asks the disk about <paramref name="path"/>. An existing entry other than a file link is
    /// memoized; a missing one never is, as a link may be created there before expiry.
    /// </summary>
    private Resolved Probe(string path)
    {
        var fullPath = NativePaths.NormalizeFullPath(path);
        try
        {
            var (resolved, fileLink) = ResolveLastSegment(fullPath);
            return resolved.Missing || fileLink
                ? resolved
                : resolved with
                {
                    Path = Remember(path, resolved.Path),
                };
        }
        catch (Exception error)
            when (error
                    is IOException
                        or UnauthorizedAccessException
                        or ArgumentException
                        or NotSupportedException
            )
        {
            return new(fullPath, Missing: false);
        }
    }

    /// <summary>
    /// <paramref name="fullPath"/> under its resolved parent, its last segment followed when
    /// that segment is a link, and whether it was a file link. Nothing exists beneath a missing
    /// parent, so a missing path costs one probe however many of its segments are missing.
    /// </summary>
    private (Resolved Entry, bool FileLink) ResolveLastSegment(string fullPath)
    {
        var trimmed = Path.TrimEndingDirectorySeparator(fullPath);
        var parent = Path.GetDirectoryName(trimmed);
        if (parent is null)
        {
            return (new(trimmed, Missing: false), false);
        }

        var (resolvedParent, parentMissing) = Resolve(parent);
        var current = Path.Combine(resolvedParent, Path.GetFileName(trimmed));
        return parentMissing ? (new(current, Missing: true), false) : Entry(current);
    }

    /// <summary>
    /// The entry at <paramref name="current"/> from one attribute read: followed when it is a
    /// link, missing when there is none or its link leads nowhere, and whether it links a file.
    /// </summary>
    private (Resolved Entry, bool FileLink) Entry(string current)
    {
        _probed?.Invoke(current);
        FileSystemInfo entry = new FileInfo(current);
        var attributes = entry.Attributes;
        var missing = attributes == (FileAttributes)(-1);
        if (missing || !attributes.HasFlag(FileAttributes.ReparsePoint))
        {
            return (new(current, missing), false);
        }

        var directory = attributes.HasFlag(FileAttributes.Directory);
        entry = directory ? new DirectoryInfo(current) : entry;
        return entry.ResolveLinkTarget(returnFinalTarget: true) is { } target
            ? (Target(NativePaths.StripVerbatim(target.FullName), target.Exists), !directory)
            : (new(current, Missing: false), false);
    }

    /// <summary>
    /// A link's final <paramref name="target"/> under its own resolved parent, which can lie
    /// beneath another link (#517). A missing one is left as spelled: a link to a path beneath
    /// itself reads as missing, and following its parents would never end.
    /// </summary>
    private Resolved Target(string target, bool exists)
    {
        return exists && Path.GetDirectoryName(target) is { } parent
            ? new(Path.Combine(Resolve(parent).Path, Path.GetFileName(target)), Missing: false)
            : new(target, !exists);
    }

    /// <summary>Memoize an absolute path; a relative one depends on the working directory.</summary>
    private string Remember(string path, string resolved)
    {
        if (!Path.IsPathFullyQualified(path))
        {
            return resolved;
        }

        if (_segments.Count >= ResolvedCapacity)
        {
            _segments.Clear();
        }

        _segments[path] = (
            resolved,
            Environment.TickCount64 + (long)ResolvedLifetime.TotalMilliseconds
        );
        return resolved;
    }
}
