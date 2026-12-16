using System.Runtime.InteropServices;

namespace SharpLsp.Sidecar.Common;

public static partial class NativePaths
{
    /// <summary>
    /// The assembly that implements what the reference assembly <paramref name="assembly"/>
    /// only declares. A targeting pack's <c>Name.Ref/version/ref/tfm/X.dll</c> — under the SDK's
    /// <c>packs</c> or the NuGet cache — maps to the shared framework's
    /// <c>shared/Name/version/X.dll</c>, at the newest installed patch of the pack's own major
    /// and minor version, in the pack's own .NET root first and this process's second. Any
    /// other package's <c>ref/tfm/X.dll</c> maps to its own <c>lib/tfm/X.dll</c>.
    /// <paramref name="assembly"/> itself when it is not under a <c>ref</c> directory, or no
    /// implementation of it is on disk. Implements [DEFINITION-METADATA-IMPLEMENTATION]
    /// (GitHub #391).
    /// </summary>
    public static string ImplementationOf(string assembly)
    {
        var reference = DirectoryOf(DirectoryOf(assembly));
        return string.Equals(NameOf(reference), "ref", Comparison)
            ? Implementations(assembly, DirectoryOf(reference)).FirstOrDefault(File.Exists)
                ?? assembly
            : assembly;
    }

    /// <summary>
    /// Where the implementation of <paramref name="assembly"/> would be, best first, for the
    /// package or targeting pack whose <paramref name="version"/> directory holds its <c>ref</c>.
    /// </summary>
    private static IEnumerable<string> Implementations(string assembly, string version)
    {
        var pack = DirectoryOf(version);
        return string.Equals(ExtensionOf(pack), ".Ref", Comparison)
            ? SharedFrameworkRoots(pack)
                .SelectMany(shared => Runtimes(shared, StemOf(pack), version))
                .Select(runtime => Resolve(runtime, NameOf(assembly)))
            : [Resolve(version, "lib", NameOf(DirectoryOf(assembly)), NameOf(assembly))];
    }

    /// <summary>The <c>shared</c> directory beside the SDK's <c>packs</c>, then the one this process runs from.</summary>
    private static string[] SharedFrameworkRoots(string pack)
    {
        var running = Path.TrimEndingDirectorySeparator(
            Portable(RuntimeEnvironment.GetRuntimeDirectory())
        );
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
        return ReleaseOf(versionDirectory) is not { } pack
            ? []
            : SubdirectoriesOf(shared)
                .Where(directory => string.Equals(NameOf(directory), framework, Comparison))
                .SelectMany(SubdirectoriesOf)
                .Select(runtime => (Path: runtime, Release: ReleaseOf(runtime)))
                .Where(runtime =>
                    runtime.Release is { } release
                    && release.Major == pack.Major
                    && release.Minor == pack.Minor
                )
                .OrderByDescending(runtime => runtime.Release)
                .Select(runtime => runtime.Path);
    }

    private static IEnumerable<string> SubdirectoriesOf(string directory)
    {
        return Directory.Exists(directory)
            ? Directory.EnumerateDirectories(
                directory,
                "*",
                new EnumerationOptions { IgnoreInaccessible = true }
            )
            : [];
    }

    /// <summary>The release a version directory names, any prerelease or build-metadata label dropped; null when it names none.</summary>
    private static Version? ReleaseOf(string versionDirectory)
    {
        return Version.TryParse(NameOf(versionDirectory).Split(['-', '+'])[0], out var release)
            ? release
            : null;
    }
}
