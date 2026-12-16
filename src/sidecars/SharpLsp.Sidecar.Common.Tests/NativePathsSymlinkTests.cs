namespace SharpLsp.Sidecar.Common.Tests;

/// <summary>Implements [SHARPLSP-ARCHITECTURE-PATHS]: links preserve identity before a build.</summary>
public sealed class NativePathsSymlinkTests : IDisposable
{
    private readonly string root = NativePaths.Temp($"path-links-{Guid.NewGuid():N}");
    private readonly string physical;
    private readonly string alias;
    private readonly PathIdentity identity;
    private int probed;

    public NativePathsSymlinkTests()
    {
        identity = new PathIdentity(CountProbe);
        physical = NativePaths.Join(root, "physical");
        alias = NativePaths.Join(root, "alias");
        _ = Directory.CreateDirectory(physical);
        File.WriteAllText(NativePaths.Join(physical, "App.cs"), "");
        _ = Directory.CreateSymbolicLink(alias, "physical");
    }

    [Theory]
    [InlineData("App.cs")]
    [InlineData("obj/Debug/net10.0/App.dll")]
    [InlineData(".agents/skills/fix/SKILL.md")]
    public void ExistingAndUnbuiltPathsShareIdentityAcrossDirectoryLinks(string relative)
    {
        var actual = NativePaths.Join(physical, relative);
        var linked = NativePaths.Join(alias, relative);
        Assert.True(identity.AreEqual(actual, linked));
        Assert.Equal(identity.IdentityOf(actual), identity.IdentityOf(linked));
        Assert.Equal(actual, NativePaths.NormalizeFullPath(actual));
        Assert.Equal(linked, NativePaths.NormalizeFullPath(linked));
        Assert.Equal(identity.WithLinksResolved(actual), identity.WithLinksResolved(linked));
        var paths = new HashSet<string>(identity) { actual, linked };
        _ = Assert.Single(paths);
        Assert.False(identity.AreEqual(actual, NativePaths.Join(alias, "Other.cs")));
    }

    /// <summary>
    /// A link's target can itself lie beneath a link: macOS spells its temporary folder
    /// through <c>/var</c>, a link to <c>/private/var</c>. Following only the last link left
    /// two identities for one project, so adopting it rewrote the user's build (#517).
    /// </summary>
    [Theory]
    [InlineData("App.cs")]
    [InlineData("obj/project.assets.json")]
    public void A_link_whose_target_lies_beneath_another_link_has_one_identity(string relative)
    {
        var nested = NativePaths.Join(physical, "Lone");
        _ = Directory.CreateDirectory(nested);
        File.WriteAllText(NativePaths.Join(nested, "App.cs"), "");
        var folder = NativePaths.Join(root, "folder-link");
        _ = Directory.CreateSymbolicLink(folder, NativePaths.Join(alias, "Lone"));
        var actual = NativePaths.Join(nested, relative);

        Assert.Equal(actual, identity.WithLinksResolved(NativePaths.Join(folder, relative)));
        Assert.True(identity.AreEqual(NativePaths.Join(folder, relative), actual));
        Assert.True(
            identity.AreEqual(
                NativePaths.Join(folder, relative),
                NativePaths.Join(alias, "Lone", relative)
            )
        );

        var file = NativePaths.Join(root, "file-link.cs");
        _ = File.CreateSymbolicLink(file, NativePaths.Join(alias, "Lone", "App.cs"));
        Assert.Equal(NativePaths.Join(nested, "App.cs"), identity.WithLinksResolved(file));

        // A target beneath its own link resolves nowhere: it ends, and equals nothing else.
        var loop = NativePaths.Join(root, "loop");
        _ = Directory.CreateSymbolicLink(loop, NativePaths.Join(loop, "inside"));
        Assert.False(identity.AreEqual(loop, actual));
    }

    [Fact]
    public void RetargetedFileLinksUseTheirCurrentIdentity()
    {
        var first = NativePaths.Join(physical, "App.cs");
        var second = NativePaths.Join(physical, "Other.cs");
        var linked = NativePaths.Join(root, "linked.cs");
        File.WriteAllText(second, "");
        _ = File.CreateSymbolicLink(linked, first);
        Assert.True(identity.AreEqual(first, linked));
        Assert.Equal(first, identity.WithLinksResolved(linked));
        File.Delete(linked);
        _ = File.CreateSymbolicLink(linked, second);
        Assert.False(identity.AreEqual(first, linked));
        Assert.True(identity.AreEqual(second, linked));
        Assert.Equal(second, identity.WithLinksResolved(linked));
    }

    [Fact]
    public void IdenticalSpellingsDoNotPayForRepeatedFilesystemProbes()
    {
        var actual = NativePaths.Join(physical, "App.cs");
        var same = new string(actual.ToCharArray());
        var probes = CountProbes(() =>
            Assert.True(Enumerable.Range(0, 100_000).All(_ => identity.AreEqual(actual, same)))
        );
        Assert.Equal(0, probes);
        Assert.True(identity.AreEqual(actual, NativePaths.Join(alias, "App.cs")));
    }

    [Fact]
    public void DistinctSpellingsProbeTheDiskOncePerPathNotPerLookup()
    {
        var actual = NativePaths.Join(physical, "App.cs");
        var other = NativePaths.Join(physical, "Other.cs");
        var linkedFile = NativePaths.Join(root, "linked.cs");
        File.WriteAllText(other, "");
        _ = File.CreateSymbolicLink(linkedFile, actual);
        var paths = new HashSet<string>(identity) { actual };
        var timer = System.Diagnostics.Stopwatch.StartNew();
        var probes = CountProbes(() =>
        {
            Assert.True(
                Enumerable
                    .Range(0, 100_000)
                    .All(_ => paths.Contains(NativePaths.Join(alias, "App.cs")))
            );
            Assert.True(Enumerable.Range(0, 100_000).All(_ => !identity.AreEqual(actual, other)));
        });
        // The five paths these lookups touch under the root (alias/App.cs, alias, App.cs,
        // physical, Other.cs) are each probed at most once per memo lifetime, however slow the
        // machine; resolving links per lookup (#358) probed 200,000 times.
        var lifetimes = 1 + (int)(timer.Elapsed / PathIdentity.ResolvedLifetime);
        Assert.True(probes <= 5 * lifetimes, $"{probes} disk probes in {timer.Elapsed}");
        Assert.Contains(linkedFile, paths);
        Assert.DoesNotContain(NativePaths.Join(alias, "Other.cs"), paths);

        File.Delete(linkedFile);
        _ = File.CreateSymbolicLink(linkedFile, other);
        Assert.DoesNotContain(linkedFile, paths);
        Assert.True(identity.AreEqual(other, linkedFile));
        Assert.Equal(other, identity.WithLinksResolved(linkedFile));
        Assert.False(identity.Remembers(linkedFile));
    }

    /// <summary>
    /// Missing paths are never memoized, so every lookup asks the disk. Per-document scans
    /// compare unbuilt outputs and source-generated paths on every request, and asking about
    /// every missing segment, twice each, timed out Windows suites (849e1cd4). Nothing exists
    /// beneath a missing directory: one probe answers, and a link created there is followed at once.
    /// </summary>
    [Fact]
    public void A_path_beneath_a_missing_directory_costs_one_probe_and_follows_a_new_link_at_once()
    {
        var unbuilt = NativePaths.Join(root, "unbuilt");
        var output = NativePaths.Join(unbuilt, "obj", "Debug", "net10.0", "App.dll");
        Assert.Equal(output, identity.WithLinksResolved(output));
        const int lookups = 1_000;
        var timer = System.Diagnostics.Stopwatch.StartNew();
        var probes = CountProbes(() =>
            Assert.True(
                Enumerable.Range(0, lookups).All(_ => identity.WithLinksResolved(output) == output)
            )
        );
        var lifetimes = 1 + (int)(timer.Elapsed / PathIdentity.ResolvedLifetime);
        Assert.True(probes >= lookups, $"a missing path must never be memoized: {probes}");
        Assert.True(probes <= lookups + lifetimes, $"{probes} disk probes for {lookups} lookups");
        Assert.False(identity.Remembers(output));
        Assert.False(identity.Remembers(unbuilt));

        _ = Directory.CreateSymbolicLink(unbuilt, "physical");
        var built = NativePaths.Join(physical, "obj", "Debug", "net10.0", "App.dll");
        Assert.Equal(built, identity.WithLinksResolved(output));
        Assert.True(
            identity.AreEqual(output, NativePaths.Join(alias, "obj/Debug/net10.0/App.dll"))
        );
        Assert.Equal(physical, identity.WithLinksResolved(unbuilt));
    }

    /// <summary>How many disk probes <paramref name="lookups"/> makes for paths under this test's root.</summary>
    private int CountProbes(Action lookups)
    {
        var before = Volatile.Read(ref probed);
        lookups();
        return Volatile.Read(ref probed) - before;
    }

    private void CountProbe(string path)
    {
        if (NativePaths.HasDirectory(path, NativePaths.NameOf(root)))
        {
            _ = Interlocked.Increment(ref probed);
        }
    }

    [Fact]
    public async Task DirectoryChangesAreFollowedOnceTheirMemoExpires()
    {
        var moved = NativePaths.Join(root, "moved");
        var inside = NativePaths.Join(moved, "App.cs");
        var actual = NativePaths.Join(physical, "App.cs");
        _ = Directory.CreateDirectory(moved);
        Assert.False(identity.AreEqual(inside, actual));
        Assert.Equal(inside, identity.WithLinksResolved(inside));
        Assert.Equal(moved, identity.WithLinksResolved(moved));

        Directory.Delete(moved);
        _ = Directory.CreateSymbolicLink(moved, "physical");
        await Task.Delay(PathIdentity.ResolvedLifetime * 2).ConfigureAwait(true);
        Assert.True(identity.AreEqual(inside, actual));
        Assert.Equal(actual, identity.WithLinksResolved(inside));
        Assert.Equal(physical, identity.WithLinksResolved(moved));
        _ = Assert.Single(new HashSet<string>(identity) { inside, actual });
        Assert.True(identity.Remembers(moved));

        var second = NativePaths.Join(root, "second");
        _ = Directory.CreateDirectory(second);
        await File.WriteAllTextAsync(NativePaths.Join(second, "App.cs"), "").ConfigureAwait(true);
        Directory.Delete(moved);
        _ = Directory.CreateSymbolicLink(moved, "second");
        await Task.Delay(PathIdentity.ResolvedLifetime * 2).ConfigureAwait(true);
        Assert.False(identity.AreEqual(inside, actual));
        Assert.True(identity.AreEqual(inside, NativePaths.Join(second, "App.cs")));
        Assert.Equal(second, identity.WithLinksResolved(moved));
    }

    public void Dispose()
    {
        Directory.Delete(root, recursive: true);
    }
}
