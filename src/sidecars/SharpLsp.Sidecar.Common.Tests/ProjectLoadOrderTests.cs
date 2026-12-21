using SharpLsp.Sidecar.Common.Solutions;

namespace SharpLsp.Sidecar.Common.Tests;

// Implements [PERF-PROGRESSIVE-LOAD]: active editor project first, then its
// transitive project references, then the rest of the solution.
public sealed class ProjectLoadOrderTests : IDisposable
{
    private readonly string _root;

    public ProjectLoadOrderTests()
    {
        _root = NativePaths.Temp("sharplsp-load-order-" + Guid.NewGuid().ToString("N"));
        _ = Directory.CreateDirectory(_root);
    }

    public void Dispose()
    {
        if (Directory.Exists(_root))
        {
            Directory.Delete(_root, recursive: true);
        }
    }

    [Fact]
    public void FSharp_active_project_and_transitive_references_load_first_from_real_fsproj_files()
    {
        var unrelated = WriteProject("Unrelated", "Unrelated.fsproj", []);
        var core = WriteProject("Core", "Core.fsproj", []);
        var mid = WriteProject("Mid", "Mid.fsproj", ["../Core/Core.fsproj"]);
        var app = WriteProject("App", "App.fsproj", ["../Mid/Mid.fsproj"]);
        var tail = WriteProject("Tail", "Tail.fsproj", []);
        var activeFile = NativePaths.Resolve(NativePaths.DirectoryOf(app), "Program.fs");

        string[] projects = [unrelated, core, mid, app, tail];
        var ordered = ProjectLoadOrder.Order(projects, activeFile);

        Assert.Equal([app, mid, core, unrelated, tail], ordered);
        Assert.Equal(projects.Length, ordered.Length);
        Assert.Equal(
            projects.ToHashSet(NativePaths.Comparer),
            ordered.ToHashSet(NativePaths.Comparer)
        );
    }

    [Fact]
    public void Deepest_owning_project_wins_and_cycles_terminate_without_duplicates()
    {
        var parent = NativePaths.Resolve(_root, "Parent", "Parent.csproj");
        var nested = NativePaths.Resolve(_root, "Parent", "Nested", "Nested.csproj");
        var sibling = NativePaths.Resolve(_root, "Sibling", "Sibling.csproj");
        var other = NativePaths.Resolve(_root, "Other", "Other.csproj");
        var activeFile = NativePaths.Resolve(_root, "Parent", "Nested", "Feature.cs");

        IReadOnlyList<string> Refs(string path)
        {
            return NativePaths.Comparer.Equals(path, nested) ? [sibling]
                : NativePaths.Comparer.Equals(path, sibling) ? [nested]
                : [];
        }

        string[] projects = [other, parent, nested, sibling];
        var ordered = ProjectLoadOrder.Order(projects, activeFile, Refs);

        Assert.Equal([nested, sibling, other, parent], ordered);
    }

    [Fact]
    public void Missing_or_unrelated_active_document_preserves_declaration_order()
    {
        var first = NativePaths.Resolve(_root, "A", "A.fsproj");
        var second = NativePaths.Resolve(_root, "B", "B.fsproj");
        var outside = NativePaths.Resolve(_root, "Elsewhere", "Loose.fs");
        string[] projects = [first, second];

        Assert.Equal(projects, ProjectLoadOrder.Order(projects, null));
        Assert.Equal(projects, ProjectLoadOrder.Order(projects, ""));
        Assert.Equal(projects, ProjectLoadOrder.Order(projects, outside));
    }

    private string WriteProject(string folder, string fileName, IReadOnlyList<string> references)
    {
        var dir = NativePaths.Resolve(_root, folder);
        _ = Directory.CreateDirectory(dir);
        var path = NativePaths.Resolve(dir, fileName);
        var refs = string.Join(
            Environment.NewLine,
            references.Select(r => $"    <ProjectReference Include=\"{r}\" />")
        );
        var xml = $"""
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>net10.0</TargetFramework>
              </PropertyGroup>
              <ItemGroup>
            {refs}
              </ItemGroup>
            </Project>
            """;
        File.WriteAllText(path, xml);
        return path;
    }
}
