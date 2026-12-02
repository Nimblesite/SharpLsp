using System.Collections.Concurrent;
using Microsoft.CodeAnalysis;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// One reference per assembly file for every file-based app in the process. Each settled
/// restore reads its references from a throwaway MSBuild workspace, and every reference it
/// returns owns private metadata, so each app held its own copy of the whole .NET reference
/// pack: 209 apps held 38,016 metadata readers and 2.8 GB (GitHub #661). Handing every app
/// the first reference made for a file lets Roslyn read that assembly, and build its symbols,
/// once. Implements [SCRIPT-FILEBASED-REFERENCES-MSBUILD] and [SIDECAR-PROCESS-MEMORY].
/// </summary>
internal static class SharedMetadataReferences
{
    private static readonly ConcurrentDictionary<string, Entry> ByFile = new(NativePaths.Comparer);

    /// <summary>The shared reference for each of <paramref name="references"/>.</summary>
    public static IReadOnlyList<PortableExecutableReference> Share(
        IEnumerable<PortableExecutableReference> references
    )
    {
        return [.. references.Select(Share)];
    }

    /// <summary>
    /// The reference already handed out for the same unchanged file with the same aliases and
    /// interop setting; otherwise this one, which later apps then share.
    /// </summary>
    private static PortableExecutableReference Share(PortableExecutableReference reference)
    {
        if (reference.FilePath is not { } file || !File.Exists(file))
        {
            return reference;
        }

        var written = File.GetLastWriteTimeUtc(file);
        var shared = ByFile.AddOrUpdate(
            file,
            _ => new Entry(written, reference),
            (_, current) => current.Written == written ? current : new Entry(written, reference)
        );
        return shared.Reference.Properties.Equals(reference.Properties)
            ? shared.Reference
            : reference;
    }

    /// <summary>The reference first made for a file, and when that file was last written.</summary>
    private sealed record Entry(DateTime Written, PortableExecutableReference Reference);
}
