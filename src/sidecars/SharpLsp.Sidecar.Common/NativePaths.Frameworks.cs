using System.Runtime.InteropServices;

namespace SharpLsp.Sidecar.Common;

public static partial class NativePaths
{
    private static readonly EnumerationOptions Accessible = new() { IgnoreInaccessible = true };

    /// <summary>
    /// The assembly that implements what the reference assembly <paramref name="assembly"/>
    /// only declares. A targeting pack's <c>Name.Ref/version/ref/tfm/X.dll</c> — under the SDK's
    /// <c>packs</c> or the NuGet cache — maps to the shared framework's
    /// <c>shared/Name/version/X.dll</c>, at the newest installed patch of the pack's own major
    /// and minor version, in the pack's own .NET root first and this process's second.
    /// <paramref name="assembly"/> itself when it is not in a targeting pack, or no such
    /// runtime carries the file. Implements [DEFINITION-METADATA-IMPLEMENTATION] (GitHub #391).
    /// </summary>
    public static string ImplementationOf(string assembly)
    {
        var reference = DirectoryOf(DirectoryOf(assembly));
        var pack = DirectoryOf(DirectoryOf(reference));
        return
            string.Equals(NameOf(reference), "ref", Comparison)
            && string.Equals(ExtensionOf(pack), ".Ref", Comparison)
            ? SharedFrameworkRoots(pack)
                .SelectMany(shared => Runtimes(shared, StemOf(pack), DirectoryOf(reference)))
                .Select(runtime => Resolve(runtime, NameOf(assembly)))
                .FirstOrDefault(File.Exists)
                ?? assembly
            : assembly;
    }

    /// <summary>The <c>shared</c> directory beside the SDK's <c>packs</c>, then the one this process runs from.</summary>
    private static string[] SharedFrameworkRoots(string pack)
    {
        var running = DirectoryOf(RuntimeEnvironment.GetRuntimeDirectory());
        return
        [
            Resolve(DirectoryOf(DirectoryOf(pack)), "shared"),
            DirectoryOf(DirectoryOf(running)),
        ];
    }

    /// <summary>
    /// The installed runtimes of <paramref name="framework"/> under <paramref name="shared"/>
    /// that share the major and minor version of the pack's <paramref name="versionDirectory"/>,
    /// newest first.
    /// </summary>
    private static IEnumerable<string> Runtimes(
        string shared,
        string framework,
        string versionDirectory
    )
    {
        var pack = ReleaseOf(versionDirectory);
        return SubdirectoriesOf(shared)
            .Where(directory => string.Equals(NameOf(directory), framework, Comparison))
            .SelectMany(SubdirectoriesOf)
            .Select(runtime => (Path: runtime, Release: ReleaseOf(runtime)))
            .Where(runtime =>
                runtime.Release is { } release
                && release.Major == pack?.Major
                && release.Minor == pack.Minor
            )
            .OrderByDescending(runtime => runtime.Release)
            .Select(runtime => runtime.Path);
    }

    private static IEnumerable<string> SubdirectoriesOf(string directory)
    {
        return Directory.Exists(directory)
            ? Directory.EnumerateDirectories(directory, "*", Accessible)
            : [];
    }

    /// <summary>The release a version directory names, any prerelease label dropped; null when it names none.</summary>
    private static Version? ReleaseOf(string versionDirectory)
    {
        return Version.TryParse(NameOf(versionDirectory).Split('-')[0], out var release)
            ? release
            : null;
    }
}
