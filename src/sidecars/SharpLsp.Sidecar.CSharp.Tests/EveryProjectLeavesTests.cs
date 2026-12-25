using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

// RS1035: these tests deliberately touch the real filesystem — the repo mandates testing
// against real files, not mocks.

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// A folder whose every project left, moved away or deleted, is opened again by the
/// host. The compiler must let go of the solution it held: a source that no longer
/// exists is otherwise still listed and its errors are published again (#636).
/// Implements [DIAG-PUSH-GATE] and [SCRIPT-DEGRADE].
/// </summary>
public sealed class EveryProjectLeavesTests : IDisposable
{
    private const string Library = """
        <Project Sdk="Microsoft.NET.Sdk">
          <PropertyGroup>
            <TargetFramework>net10.0</TargetFramework>
            <OutputType>Library</OutputType>
          </PropertyGroup>
        </Project>
        """;

    private const string Broken = """
        namespace App;

        public class Broken
        {
            public int Wrong() => "text";
        }
        """;

    private const string Sound = """
        namespace App;

        public class Sound
        {
            public int Right() => 1;
        }
        """;

    private const string WrongType = "CS0029";

    private readonly ProjectlessWorkspaceFixture _fixture = new("every-project-leaves");

    public void Dispose()
    {
        _fixture.Dispose();
    }

    [Fact]
    public async Task A_folder_opened_again_after_its_last_project_left_holds_nothing_of_it()
    {
        var project = _fixture.Write("App/App.csproj", Library);
        var broken = _fixture.Write("App/Broken.cs", Broken);
        using var manager = new WorkspaceManager();

        // 1. The folder holds one project: its source is listed and its error reported.
        await OpensAsync(manager);
        Assert.True(manager.IsLoaded);
        Assert.Equal("loaded", manager.Status);
        Assert.Equal([broken], await ListedAsync(manager), NativePaths.Comparer);
        var found = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, broken);
        Assert.Contains(found, d => d.Code == WrongType && d.Severity == "Error");

        // 2. The project and its source leave, and the folder is opened again: the
        //    open succeeds, nothing is loaded or listed, and the old source has no
        //    compiler finding left.
        Directory.Delete(NativePaths.DirectoryOf(project), true);
        await OpensAsync(manager);
        Assert.False(manager.IsLoaded);
        Assert.Equal("not_loaded", manager.Status);
        Assert.Empty(await ListedAsync(manager));
        var projects = await manager.GetProjectsAsync();
        Assert.True(projects.IsOk, projects.IsError ? !projects : string.Empty);
        Assert.Empty(+projects);
        var gone = await manager.GetDiagnosticsAsync(broken);
        Assert.DoesNotContain(gone.Match(value => value, _ => []), d => d.Code == WrongType);

        // 3. Opened once more with still no project: the same, and no failure.
        await OpensAsync(manager);
        Assert.False(manager.IsLoaded);
        Assert.Empty(await ListedAsync(manager));

        // 4. A project arrives again: it is loaded, and only what it holds is listed.
        _ = _fixture.Write("App/App.csproj", Library);
        var sound = _fixture.Write("App/Sound.cs", Sound);
        await OpensAsync(manager);
        Assert.True(manager.IsLoaded);
        Assert.Equal([sound], await ListedAsync(manager), NativePaths.Comparer);
        var clean = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, sound);
        Assert.DoesNotContain(clean, d => d.Severity == "Error");
    }

    [Fact]
    public async Task A_folder_that_never_had_a_project_opens_as_before()
    {
        using var manager = new WorkspaceManager();

        // 1. No project: the open succeeds and defers everything to the first document.
        await OpensAsync(manager);
        Assert.False(manager.IsLoaded);
        Assert.Equal("not_loaded", manager.Status);
        Assert.Empty(await ListedAsync(manager));

        // 2. A loose file-based app opened in it is loaded, and stays loaded when the
        //    folder is opened again: only a solution of projects is let go.
        var loose = _fixture.Write("Loose.cs", "System.Console.WriteLine(1);\n");
        var app = await ProjectlessWorkspaceFixture.OpenAsync(manager, loose);
        Assert.True(app.IsOk, app.IsError ? !app : string.Empty);
        Assert.True(manager.IsLoaded);
        await OpensAsync(manager);
        Assert.True(manager.IsLoaded);
        var answers = await manager.GetDiagnosticsAsync(loose);
        Assert.True(answers.IsOk, answers.IsError ? !answers : string.Empty);
    }

    /// <summary>Open the fixture's folder, which must succeed.</summary>
    private async Task OpensAsync(WorkspaceManager manager)
    {
        var opened = await ProjectlessWorkspaceFixture.OpenAsync(manager, _fixture.Root);
        Assert.True(opened.IsOk, opened.IsError ? !opened : string.Empty);
    }

    /// <summary>The source paths the compiler lists.</summary>
    private static async Task<List<string>> ListedAsync(WorkspaceManager manager)
    {
        var listed = await manager.GetDocumentsAsync();
        Assert.True(listed.IsOk, listed.IsError ? !listed : string.Empty);
        return [.. (+listed).Select(document => document.FilePath)];
    }
}
