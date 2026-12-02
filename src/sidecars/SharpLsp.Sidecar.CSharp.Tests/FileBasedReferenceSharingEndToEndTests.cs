using Microsoft.CodeAnalysis;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

// CA1515: xunit requires public test classes.
#pragma warning disable CA1515

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// Every settled file-based app must SHARE the metadata of the reference assemblies
/// it has in common with the apps already open (GitHub #661).
///
/// Each settled restore took its references from a throwaway MSBuild workspace, so
/// every app held a private copy of the whole .NET reference pack: 209 apps opened
/// from a corpus folder held 38,016 MetadataReaders and 2.8 GB, and the copies
/// were never released. Two apps referencing the same assembly file must resolve
/// to one metadata identity, so Roslyn reads it, and builds its symbols, once.
/// Implements [SCRIPT-FILEBASED-REFERENCES-MSBUILD] and [SIDECAR-PROCESS-MEMORY].
/// </summary>
public sealed class FileBasedReferenceSharingEndToEndTests : IDisposable
{
    private readonly ProjectlessWorkspaceFixture _fixture = new("reference-sharing");

    public void Dispose()
    {
        _fixture.Dispose();
    }

    [Fact]
    public async Task Settled_file_based_apps_share_one_copy_of_each_reference_assembly()
    {
        using var manager = new WorkspaceManager();

        // Interaction 1: one app settles onto the SDK's own reference assemblies.
        var first = _fixture.Write("one/First.cs", "Console.WriteLine(1);\n");
        var firstReferences = await SettledReferencesAsync(manager, first);
        Assert.True(firstReferences.Count > 100, $"the reference pack: {firstReferences.Count}");
        Assert.Empty(await ProjectlessWorkspaceFixture.ErrorsAsync(manager, first));

        // Interaction 2: an unrelated app in another folder settles onto the same files,
        // and every one of them is the SAME metadata, not a second copy.
        var second = _fixture.Write("two/Second.cs", "Console.WriteLine(2);\n");
        var secondReferences = await SettledReferencesAsync(manager, second);
        var shared = SharedFiles(firstReferences, secondReferences);
        Assert.True(shared.Count > 100, $"both apps reference the pack: {shared.Count}");
        var copies = shared.Where(file =>
            !SameMetadata(firstReferences[file], secondReferences[file])
        );
        Assert.Empty(copies);
        Assert.Empty(await ProjectlessWorkspaceFixture.ErrorsAsync(manager, second));

        // Interaction 3: a third app shares with both, and the first still compiles
        // against the shared copy.
        var third = _fixture.Write("three/Third.cs", "Console.WriteLine(3);\n");
        var thirdReferences = await SettledReferencesAsync(manager, third);
        Assert.All(SharedFiles(firstReferences, thirdReferences), file =>
            Assert.True(SameMetadata(firstReferences[file], thirdReferences[file]), file)
        );
        Assert.Empty(await ProjectlessWorkspaceFixture.ErrorsAsync(manager, first));
        Assert.Empty(await ProjectlessWorkspaceFixture.ErrorsAsync(manager, third));
    }

    /// <summary>Open an app, wait for its restore to settle, and key its references by file.</summary>
    private static async Task<
        Dictionary<string, PortableExecutableReference>
    > SettledReferencesAsync(WorkspaceManager manager, string path)
    {
        var opened = await ProjectlessWorkspaceFixture
            .OpenAsync(manager, path)
            .ConfigureAwait(false);
        Assert.False(opened.IsError, opened.Match(_ => "ok", error => error));
        _ = await ProjectlessWorkspaceFixture
            .SettledDiagnosticsAsync(manager, path)
            .ConfigureAwait(false);
        var document = await manager
            .FindDocumentAsync(path, CancellationToken.None)
            .ConfigureAwait(false);
        Assert.NotNull(document);
        return document
            .Project.MetadataReferences.OfType<PortableExecutableReference>()
            .Where(reference => reference.FilePath is { } file && NativePaths.IsRooted(file))
            .ToDictionary(
                reference => reference.FilePath!,
                reference => reference,
                NativePaths.Comparer
            );
    }

    private static List<string> SharedFiles(
        Dictionary<string, PortableExecutableReference> left,
        Dictionary<string, PortableExecutableReference> right
    )
    {
        return [.. left.Keys.Where(right.ContainsKey)];
    }

    private static bool SameMetadata(
        PortableExecutableReference left,
        PortableExecutableReference right
    )
    {
        return left.GetMetadataId() == right.GetMetadataId();
    }
}
