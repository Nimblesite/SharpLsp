using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;
using VoidResult = Outcome.Result<Outcome.Unit, string>;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// [DIAG-RESTORE] The NuGet restore gate runs BEFORE the compiler workspace exists: a project
/// whose restore fails opens nothing and says why, instead of loading a workspace whose every
/// package reference is an unresolved-type error. Repairing the project lets the same manager
/// open it. The failing package comes from an empty local feed, so the failure is offline
/// and deterministic.
/// </summary>
public sealed class WorkspaceRestoreGateTests : IDisposable
{
    private const string MissingPackage = "SharpLsp.Restore.Gate.Missing";

    private readonly string _root = NativePaths.Temp($"sharplsp-restore-gate-{Guid.NewGuid():N}");
    private readonly WorkspaceManager _manager = new();
    private string ProjectPath => NativePaths.Join(_root, "Gated.csproj");

    public void Dispose()
    {
        _manager.Dispose();
        if (Directory.Exists(_root))
        {
            Directory.Delete(_root, true);
        }
    }

    [Fact]
    public async Task A_failed_restore_opens_no_workspace_and_says_why_and_a_repair_opens_it()
    {
        await WriteLocalFeedAsync();
        await File.WriteAllTextAsync(NativePaths.Join(_root, "Gated.cs"), "class Gated { }");
        await File.WriteAllTextAsync(ProjectPath, ProjectXml(MissingPackage));

        // Interaction 1 — the restore fails, so the workspace is never created.
        var refused = await _manager.OpenAsync(ProjectPath);
        var reason = FailureOf(refused, "a project whose restore failed must not open");
        Assert.Contains(MissingPackage, reason, StringComparison.Ordinal);
        Assert.False(_manager.IsLoaded, "no compiler workspace exists after a failed restore");

        // Interaction 2 — the repaired project restores and opens on the same manager.
        await File.WriteAllTextAsync(ProjectPath, ProjectXml(null));
        var opened = await _manager.OpenAsync(ProjectPath);
        Assert.False(opened.IsError, opened.Match(_ => "ok", error => error));
        Assert.True(_manager.IsLoaded, "the repaired project loads");
    }

    [Fact]
    public async Task A_failed_restore_only_excludes_its_project_and_dependents_from_the_solution()
    {
        await WriteLocalFeedAsync();
        var broken = await WriteProjectAsync("Broken", ProjectXml(MissingPackage));
        var healthy = await WriteProjectAsync("Healthy", ProjectXml(null));
        var dependent = await WriteProjectAsync(
            "Dependent",
            ProjectXml(null, "../Broken/Broken.csproj")
        );
        var solution = NativePaths.Join(_root, "Partial.slnx");
        await File.WriteAllTextAsync(
            solution,
            """
            <Solution>
              <Project Path="Broken/Broken.csproj" />
              <Project Path="Healthy/Healthy.csproj" />
              <Project Path="Dependent/Dependent.csproj" />
            </Solution>
            """
        );

        await AssertLoadedAsync(solution, healthy, null, null);
        var edit = await _manager.UpdateDocumentTextAsync(
            NativePaths.Join(_root, "Dependent", "Dependent.cs"),
            "public class Dependent { }"
        );
        var reason = FailureOf(edit, "opening a file cannot bypass its failed restore dependency");
        Assert.Contains(dependent, reason, StringComparison.Ordinal);
        Assert.True(
            reason.Contains(broken, StringComparison.Ordinal)
                || reason.Contains(MissingPackage, StringComparison.Ordinal),
            reason
        );
        await File.WriteAllTextAsync(broken, ProjectXml(null));
        await AssertLoadedAsync(solution, healthy, broken, dependent);
    }

    [Fact]
    public async Task A_failed_restore_in_a_folder_only_excludes_its_project_and_reports_a_project_diagnostic()
    {
        await WriteLocalFeedAsync();
        var broken = await WriteProjectAsync("Broken", ProjectXml(MissingPackage));
        var healthy = await WriteProjectAsync("Healthy", ProjectXml(null));
        var dependent = await WriteProjectAsync(
            "Dependent",
            ProjectXml(null, "../Broken/Broken.csproj")
        );

        // Interaction 1 — folder open without a solution isolates Broken + Dependent and loads Healthy.
        await AssertLoadedAsync(_root, healthy, null, null);
        var projects = await _manager.GetProjectsAsync(CancellationToken.None);
        var listed = projects.Match(
            items => items.Select(item => item.FilePath).ToArray(),
            error => throw new InvalidOperationException(error)
        );
        Assert.Contains(healthy, listed, NativePaths.Comparer);
        Assert.Contains(broken, listed, NativePaths.Comparer);
        Assert.Contains(dependent, listed, NativePaths.Comparer);

        var brokenDiagnostics = await ProjectDiagnosticsOfAsync(broken);
        var brokenFinding = Assert.Single(brokenDiagnostics);
        Assert.Equal("SLSPC0001", brokenFinding.Code);
        Assert.Equal("Error", brokenFinding.Severity);
        Assert.Contains(MissingPackage, brokenFinding.Message, StringComparison.Ordinal);

        var dependentDiagnostics = await ProjectDiagnosticsOfAsync(dependent);
        var dependentFinding = Assert.Single(dependentDiagnostics);
        Assert.Equal("SLSPC0001", dependentFinding.Code);
        Assert.Equal("Error", dependentFinding.Severity);
        Assert.True(
            dependentFinding.Message.Contains(broken, StringComparison.Ordinal)
                || dependentFinding.Message.Contains(MissingPackage, StringComparison.Ordinal),
            dependentFinding.Message
        );

        var healthyDiagnostics = await ProjectDiagnosticsOfAsync(healthy);
        Assert.Empty(healthyDiagnostics);

        // Interaction 2 — editing a file in Dependent still surfaces the failed restore.
        var edit = await _manager.UpdateDocumentTextAsync(
            NativePaths.Join(_root, "Dependent", "Dependent.cs"),
            "public class Dependent { }"
        );
        var reason = FailureOf(edit, "opening a file in a folder cannot bypass a failed restore");
        Assert.Contains(dependent, reason, StringComparison.Ordinal);

        // Interaction 3 — repairing Broken and reopening loads all three and clears SLSPC0001.
        await File.WriteAllTextAsync(broken, ProjectXml(null));
        await AssertLoadedAsync(_root, healthy, broken, dependent);
        Assert.Empty(await ProjectDiagnosticsOfAsync(broken));
        Assert.Empty(await ProjectDiagnosticsOfAsync(dependent));
    }

    private async Task<List<DiagnosticResult>> ProjectDiagnosticsOfAsync(string project)
    {
        var result = await _manager
            .GetProjectDiagnosticsAsync(project, CancellationToken.None)
            .ConfigureAwait(false);
        return result.Match(items => items, error => throw new InvalidOperationException(error));
    }

    private static string FailureOf(VoidResult result, string expected)
    {
        Assert.True(result.IsError, expected);
        var reason = result.Match(_ => string.Empty, error => error);
        Assert.False(string.IsNullOrWhiteSpace(reason), "the failure says why");
        return reason;
    }

    private async Task AssertLoadedAsync(string solution, params string?[] projects)
    {
        var opened = await _manager.OpenAsync(solution).ConfigureAwait(false);
        Assert.True(opened.IsOk, opened.Match(_ => "ok", error => error));
        Assert.Equal(projects.AsEnumerable(), await LoadedProjectsAsync().ConfigureAwait(false));
    }

    private Task<string?[]> LoadedProjectsAsync()
    {
        return Task.WhenAll(
            ProjectOfAsync("Healthy"),
            ProjectOfAsync("Broken"),
            ProjectOfAsync("Dependent")
        );
    }

    private async Task<string?> ProjectOfAsync(string name)
    {
        var source = NativePaths.Join(_root, name, name + ".cs");
        var framework = await _manager
            .GetTargetFrameworksAsync(source, CancellationToken.None)
            .ConfigureAwait(false);
        return framework.Match(
            context => context.Project,
            error => throw new InvalidOperationException(error)
        );
    }

    private async Task<string> WriteProjectAsync(string name, string xml)
    {
        var folder = NativePaths.Join(_root, name);
        _ = Directory.CreateDirectory(folder);
        var project = NativePaths.Join(folder, name + ".csproj");
        await File.WriteAllTextAsync(project, xml).ConfigureAwait(false);
        await File.WriteAllTextAsync(
                NativePaths.Join(folder, name + ".cs"),
                $"public class {name} {{ }}"
            )
            .ConfigureAwait(false);
        return project;
    }

    private async Task WriteLocalFeedAsync()
    {
        var feed = NativePaths.Join(_root, "feed");
        _ = Directory.CreateDirectory(feed);
        await File.WriteAllTextAsync(
                NativePaths.Join(_root, "nuget.config"),
                $"""
                <configuration>
                  <packageSources>
                    <clear />
                    <add key="local" value="{feed}" />
                  </packageSources>
                </configuration>
                """
            )
            .ConfigureAwait(false);
    }

    private static string ProjectXml(string? package, string? project = null)
    {
        var reference = package is null
            ? string.Empty
            : $"<ItemGroup><PackageReference Include=\"{package}\" Version=\"1.0.0\" /></ItemGroup>";
        var dependency = project is null
            ? string.Empty
            : $"<ItemGroup><ProjectReference Include=\"{project}\" /></ItemGroup>";
        return "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>"
            + $"<OutputType>Library</OutputType></PropertyGroup>{reference}{dependency}</Project>";
    }
}
