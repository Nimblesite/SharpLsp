using System.Diagnostics;
using SharpLsp.Sidecar.CSharp.Workspace;

// CA1515: xUnit requires the public partial test class.
// RS1035: these end-to-end tests deliberately exercise real files and real MSBuild state.

namespace SharpLsp.Sidecar.CSharp.Tests;

public sealed partial class FileBasedPackageSpecEndToEndTests
{
    /// <summary>
    /// A folder of loose files opens as one app per file. Each restore is a `dotnet` process
    /// and an MSBuild host, so a folder of a hundred once started a hundred of both at once.
    /// Every app still settles, with at most two restoring together, and one that was edited
    /// while it waited restores only what it was left as. Implements [SCRIPT-FILEBASED-REFERENCES-TURNS].
    /// </summary>
    [Fact]
    public async Task A_folder_of_loose_files_restores_two_at_a_time_and_every_app_settles()
    {
        var apps = Enumerable
            .Range(0, 8)
            .Select(index => _fixture.Write($"Loose{index}.cs", $"Console.WriteLine({index});\n"))
            .ToArray();
        var roots = apps.Select(PrepareRestoreRoot).ToArray();
        using var manager = new WorkspaceManager();
        AssertSucceeded(await ProjectlessWorkspaceFixture.OpenAsync(manager, _fixture.Root));
        foreach (var app in apps)
        {
            AssertSucceeded(await OpenRootAsync(manager, app));
        }
        AssertSucceeded(await manager.UpdateDocumentTextAsync(apps[^1], PackageApp("13.0.3", 7)));

        var most = await MostRestoringTogetherAsync(manager, roots);

        Assert.InRange(most, 1, 2);
        Assert.Equal("loaded", manager.Status);
        Assert.Equal(apps.Length, manager.PackageRestores);
        foreach (var app in apps)
        {
            var diagnostics = await DiagnosticsAsync(manager, app);
            Assert.Empty(Errors(diagnostics));
            Assert.DoesNotContain(diagnostics, item => item.Code == DegradationCode);
        }
        var json = new HoverProbe(apps[^1], 2, 20, "Newtonsoft.Json.JsonConvert");
        _ = await WaitHoverAsync(manager, json);
    }

    /// <summary>The most restore projects on disk at once, until every app has settled.</summary>
    private static async Task<int> MostRestoringTogetherAsync(
        WorkspaceManager manager,
        string[] restoreRoots
    )
    {
        var most = 0;
        var elapsed = Stopwatch.StartNew();
        while (elapsed.Elapsed < ResolutionTimeout && manager.Status != "loaded")
        {
            most = Math.Max(most, restoreRoots.Sum(root => RestoreProjects(root).Length));
            await Task.Delay(20).ConfigureAwait(false);
        }
        return most;
    }
}
