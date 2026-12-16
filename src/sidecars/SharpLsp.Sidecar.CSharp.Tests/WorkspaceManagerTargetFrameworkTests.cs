using System.Diagnostics;
using System.Xml.Linq;
using Microsoft.CodeAnalysis;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// A multi-targeted C# project is one Roslyn project per framework, so one source file is one
/// document per framework. Requests answer from the ACTIVE framework — the first of
/// <c>&lt;TargetFrameworks&gt;</c> until the whole project is switched — and an edit must reach
/// every framework's copy. The project is real: written, restored, and loaded through
/// <see cref="WorkspaceManager"/>. Implements [NETFX-PROJECTS-CSHARP] and [NETFX-CONTEXT].
/// </summary>
public sealed class WorkspaceManagerTargetFrameworkTests : IDisposable
{
    private const string ProbeSource = """
        namespace Fx;

        public static class Probe
        {
        #if NETFRAMEWORK
            public static string OnFramework => "framework";
        #else
            public static string OnModern => "modern";
        #endif
        }

        """;

    private static readonly string[] Declared = ["net48", "net10.0"];

    private readonly string _root = NativePaths.Temp($"sharplsp-wm-tfm-{Guid.NewGuid():N}");
    private readonly string _project;
    private readonly string _probe;

    public WorkspaceManagerTargetFrameworkTests()
    {
        _project = WriteProject("Probe", "<TargetFrameworks>net48;net10.0</TargetFrameworks>");
        _probe = NativePaths.Join(_root, "Probe", "Probe.cs");
        File.WriteAllText(_probe, ProbeSource);
        Restore(_project);
    }

    public void Dispose()
    {
        try
        {
            Directory.Delete(_root, true);
        }
        catch (IOException) { }
    }

    [Fact]
    public async Task A_project_answers_from_its_first_framework_until_the_whole_project_is_switched()
    {
        using var manager = await OpenAsync(_project);
        var context = AssertOk(await manager.GetTargetFrameworksAsync(_probe, default));
        Assert.Equal("net48", context.Active);
        Assert.Equal(Declared, context.Available);
        Assert.Equal(_project, context.Project);
        Assert.NotNull(await HoverAsync(manager, "OnFramework"));
        Assert.Null(await HoverAsync(manager, "OnModern"));

        var switched = AssertOk(await manager.SetTargetFrameworkAsync(_probe, "net10.0", default));
        Assert.Equal("net10.0", switched.Active);
        Assert.Equal(Declared, switched.Available);
        Assert.NotNull(await HoverAsync(manager, "OnModern"));
        Assert.Null(await HoverAsync(manager, "OnFramework"));
    }

    [Fact]
    public async Task An_edit_reaches_every_framework_copy_of_the_document()
    {
        using var manager = await OpenAsync(_project);
        var edited = ProbeSource.Replace(
            "public static class Probe\n{",
            "public static class Probe\n{\n    public static string Added => \"added\";",
            StringComparison.Ordinal
        );
        Assert.False((await manager.UpdateDocumentTextAsync(_probe, edited)).IsError);
        Assert.NotNull(await HoverAsync(manager, "Added", edited));

        _ = AssertOk(await manager.SetTargetFrameworkAsync(_probe, "net10.0", default));
        Assert.NotNull(await HoverAsync(manager, "Added", edited));
    }

    [Fact]
    public async Task An_undeclared_framework_fails_by_name_and_a_file_no_project_compiles_has_none()
    {
        using var manager = await OpenAsync(_project);
        var unknown = await manager.SetTargetFrameworkAsync(_probe, "net99.0", default);
        Assert.True(unknown.IsError);
        Assert.Contains(
            "net99.0 is not a target framework of Probe.csproj",
            !unknown ?? "",
            StringComparison.Ordinal
        );

        var foreign = await manager.GetTargetFrameworksAsync(
            NativePaths.Join(_root, "Nowhere.cs"),
            default
        );
        var none = AssertOk(foreign);
        Assert.Null(none.Active);
        Assert.Empty(none.Available);
        Assert.Null(none.Project);
        Assert.Equal(
            "net48",
            AssertOk(await manager.GetTargetFrameworksAsync(_probe, default)).Active
        );
    }

    /// <summary>A name ending in <c>(tfm)</c> is the project's own name, not a framework context.</summary>
    [Theory]
    [InlineData("Single")]
    [InlineData("Utility(net48)")]
    public async Task A_single_target_project_has_no_framework_to_choose(string name)
    {
        var single = WriteProject(name, "<TargetFramework>net10.0</TargetFramework>");
        var source = NativePaths.Join(_root, name, "Single.cs");
        await File.WriteAllTextAsync(source, "namespace Fx;\n\npublic static class Single { }\n");
        Restore(single);
        using var manager = await OpenAsync(single);
        var context = AssertOk(await manager.GetTargetFrameworksAsync(source, default));
        Assert.Null(context.Active);
        Assert.Empty(context.Available);
        Assert.Equal(single, context.Project);
        var refused = await manager.SetTargetFrameworkAsync(source, "net48", default);
        Assert.True(refused.IsError, "a single-target project has no framework to switch to");
    }

    [Fact]
    public async Task A_multi_targeted_project_named_like_a_framework_answers_its_declared_frameworks()
    {
        var name = "Tool(net10.0)";
        var tool = WriteProject(name, "<TargetFrameworks>net48;net10.0</TargetFrameworks>");
        var source = NativePaths.Join(_root, name, "Tool.cs");
        await File.WriteAllTextAsync(source, "namespace Fx;\n\npublic static class Tool { }\n");
        Restore(tool);
        using var manager = await OpenAsync(tool);
        var context = AssertOk(await manager.GetTargetFrameworksAsync(source, default));
        Assert.Equal("net48", context.Active);
        Assert.Equal(Declared, context.Available);
        Assert.Equal(tool, context.Project);
        var switched = AssertOk(await manager.SetTargetFrameworkAsync(source, "net10.0", default));
        Assert.Equal(("net10.0", tool), (switched.Active, switched.Project));
        Assert.Equal(Declared, switched.Available);
    }

    private const string SharedSource = """
        namespace Fx;

        public static class Shared
        {
            public static string Value => "shared";
        }

        """;

    private const string UserSource = """
        namespace Fx;

        public static class User
        {
            public static string Read() => Shared.Value;
        }

        """;

    private const string ShapeSource = """
        namespace Fx;

        public interface IShape
        {
            string Name { get; }
        }

        """;

    private const string CircleSource = """
        namespace Fx;

        public sealed class Circle : IShape
        {
            public string Name => Shared.Value;
        }

        """;

    [Fact]
    public async Task A_use_counts_once_however_many_frameworks_compile_it()
    {
        // Both frameworks compile User.cs, so each framework's copy holds its one use of
        // Shared.Value. A project-wide query answers from the ACTIVE copy alone.
        var shared = NativePaths.Join(_root, "Probe", "Shared.cs");
        await File.WriteAllTextAsync(shared, SharedSource);
        await File.WriteAllTextAsync(NativePaths.Join(_root, "Probe", "User.cs"), UserSource);
        using var manager = await OpenAsync(_project);
        await AssertOneUseAsync(manager, shared, "User.cs", "Read");

        _ = AssertOk(await manager.SetTargetFrameworkAsync(shared, "net10.0", default));
        await AssertOneUseAsync(manager, shared, "User.cs", "Read");
    }

    [Fact]
    public async Task A_reader_on_another_framework_is_searched_through_the_build_it_compiles_against()
    {
        // App answers from net10.0 while Probe, which it references, answers from net48, so
        // App compiles against Probe's net10.0 build. Queries from Probe still reach App.
        var shared = NativePaths.Join(_root, "Probe", "Shared.cs");
        var shape = NativePaths.Join(_root, "Probe", "Shape.cs");
        await File.WriteAllTextAsync(shared, SharedSource);
        await File.WriteAllTextAsync(shape, ShapeSource);
        var circle = NativePaths.Join(_root, "App", "Circle.cs");
        var app = WriteReader("App");
        await File.WriteAllTextAsync(circle, CircleSource);
        Restore(app);
        using var manager = await OpenAsync(app);
        _ = AssertOk(await manager.SetTargetFrameworkAsync(circle, "net10.0", default));
        Assert.Equal(
            "net48",
            AssertOk(await manager.GetTargetFrameworksAsync(shared, default)).Active
        );

        await AssertOneUseAsync(manager, shared, "Circle.cs", "Name");
        await AssertOneImplementationAsync(manager, shape);
    }

    private const string BrokenSource = """
        namespace Fx;

        public static class Broken
        {
            public static int Read()
            {
                int unused;
                return Missing.Value;
            }
        }

        """;

    [Fact]
    public async Task A_framework_project_reports_its_errors_and_warnings_per_file_and_solution_wide()
    {
        // Implements [NETFX-PROJECTS-CSHARP]: net48 is the active framework, and its
        // compilation reports the same errors and warnings as any modern project.
        var broken = NativePaths.Join(_root, "Probe", "Broken.cs");
        await File.WriteAllTextAsync(broken, BrokenSource);
        using var manager = await OpenAsync(_project);
        Assert.Equal(
            "net48",
            AssertOk(await manager.GetTargetFrameworksAsync(broken, default)).Active
        );
        AssertBroken(AssertOk(await manager.GetDiagnosticsAsync(broken, default)));
        var all = AssertOk(await manager.PullDiagnosticsAsync(default));
        AssertBroken(all[broken]);

        _ = AssertOk(await manager.SetTargetFrameworkAsync(broken, "net10.0", default));
        AssertBroken(AssertOk(await manager.GetDiagnosticsAsync(broken, default)));
    }

    private static void AssertBroken(List<DiagnosticResult> diagnostics)
    {
        var error = Assert.Single(diagnostics, diagnostic => diagnostic.Code == "CS0103");
        Assert.Equal(("Error", 7, 15), (error.Severity, error.StartLine, error.StartCharacter));
        Assert.Contains("'Missing'", error.Message, StringComparison.Ordinal);
        var warning = Assert.Single(diagnostics, diagnostic => diagnostic.Code == "CS0168");
        Assert.Equal(
            ("Warning", 6, 12),
            (warning.Severity, warning.StartLine, warning.StartCharacter)
        );
    }

    private static async Task AssertOneUseAsync(
        WorkspaceManager manager,
        string shared,
        string user,
        string caller
    )
    {
        var (line, character) = Locate(SharedSource, "Value");
        var lenses = AssertOk(await manager.GetCodeLensesAsync(shared, default));
        Assert.Equal("1 reference", Assert.Single(lenses, lens => lens.Line == line).Title);
        Assert.Equal("1 reference", Assert.Single(lenses, lens => lens.Line == line - 2).Title);
        var references = AssertOk(
            await manager.GetReferencesAsync(shared, line, character, includeDeclaration: true)
        );
        Assert.Equal(
            ["Shared.cs", user],
            references.Locations.Select(location => NativePaths.NameOf(location.FilePath))
        );
        var calls = AssertOk(await manager.GetIncomingCallsAsync(shared, line, character));
        var call = Assert.Single(calls);
        Assert.Equal((caller, user), (call.Name, NativePaths.NameOf(call.FilePath)));
        _ = Assert.Single(call.FromRanges);
        var highlights = AssertOk(
            await manager.GetDocumentHighlightsAsync(shared, line, character)
        );
        Assert.Equal(3, Assert.Single(highlights.Highlights).Kind);
    }

    private static async Task AssertOneImplementationAsync(WorkspaceManager manager, string shape)
    {
        var (line, character) = Locate(ShapeSource, "IShape");
        var lenses = AssertOk(await manager.GetCodeLensesAsync(shape, default));
        Assert.Equal(
            ["1 reference", "1 implementation"],
            lenses.Where(lens => lens.Line == line).Select(lens => lens.Title)
        );
        var found = AssertOk(await manager.GetImplementationsAsync(shape, line, character));
        Assert.Equal("Circle.cs", NativePaths.NameOf(Assert.Single(found.Locations).FilePath));
        var subtypes = AssertOk(await manager.GetSubtypesAsync(shape, line, character));
        Assert.Equal("Circle", Assert.Single(subtypes).Name);
    }

    private static (int Line, int Character) Locate(string source, string identifier)
    {
        var lines = source.Split('\n');
        var line = Array.FindIndex(lines, text =>
            text.Contains(identifier, StringComparison.Ordinal)
        );
        return (line, lines[line].IndexOf(identifier, StringComparison.Ordinal) + 1);
    }

    /// <summary>A project on both frameworks that references the Probe project.</summary>
    private string WriteReader(string name)
    {
        var path = WriteProject(name, "<TargetFrameworks>net48;net10.0</TargetFrameworks>");
        var project = XDocument.Load(path);
        project.Root!.Add(
            new XElement(
                "ItemGroup",
                new XElement("ProjectReference", new XAttribute("Include", _project))
            )
        );
        project.Save(path);
        return path;
    }

    private async Task<string?> HoverAsync(
        WorkspaceManager manager,
        string identifier,
        string? source = null
    )
    {
        var lines = (source ?? ProbeSource).Split('\n');
        var line = Array.FindIndex(lines, text =>
            text.Contains(identifier, StringComparison.Ordinal)
        );
        var character = lines[line].IndexOf(identifier, StringComparison.Ordinal) + 1;
        return AssertOk(await manager.GetHoverAsync(_probe, line, character))?.Contents;
    }

    /// <summary>
    /// Every query asks, project by project, which framework answers. The root's path identity
    /// matches the project files, so the next question asks it, never the disk about each
    /// project again. [SHARPLSP-ARCHITECTURE-PATHS] [SHARPLSP-ARCHITECTURE-STATE]
    /// </summary>
    [Fact]
    public void Choosing_the_active_framework_is_remembered_by_the_root()
    {
        var other = WriteProject("Other", "<TargetFrameworks>net48;net10.0</TargetFrameworks>");
        using var workspace = new AdhocWorkspace();
        var solution = new[] { _project, other }
            .SelectMany(file => Declared.Select(framework => Context(file, framework)))
            .Aggregate(workspace.CurrentSolution, (current, info) => current.AddProject(info));
        var state = new CSharpState();
        Assert.False(state.Paths.Remembers(_project));

        var active = solution.Projects.Where(p => TargetFrameworks.IsActive(solution, p, state));

        Assert.Equal(["Probe(net48)", "Other(net48)"], active.Select(project => project.Name));
        Assert.True(state.Paths.Remembers(_project));
        Assert.True(state.Paths.Remembers(other));
    }

    private static ProjectInfo Context(string file, string framework)
    {
        var name = $"{NativePaths.StemOf(file)}({framework})";
        return ProjectInfo.Create(
            ProjectId.CreateNewId(),
            VersionStamp.Default,
            name,
            name,
            LanguageNames.CSharp,
            filePath: file
        );
    }

    private string WriteProject(string name, string frameworks)
    {
        var directory = NativePaths.Join(_root, name);
        _ = Directory.CreateDirectory(directory);
        var path = NativePaths.Join(directory, $"{name}.csproj");
        File.WriteAllText(
            path,
            $"<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    {frameworks}\n  </PropertyGroup>\n</Project>\n"
        );
        return path;
    }

    private static async Task<WorkspaceManager> OpenAsync(string project)
    {
        var manager = new WorkspaceManager();
        var open = await manager.OpenAsync(project);
        Assert.False(open.IsError, open.Match(_ => "ok", error => error));
        return manager;
    }

    private static TValue AssertOk<TValue>(Outcome.Result<TValue, string> result)
    {
        Assert.False(result.IsError, result.Match(_ => "ok", error => error));
        return +result;
    }

    private static void Restore(string project)
    {
        var start = new ProcessStartInfo("dotnet", $"restore \"{project}\" --nologo -v quiet")
        {
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        };
        using var process = Process.Start(start)!;
        var output = process.StandardOutput.ReadToEnd() + process.StandardError.ReadToEnd();
        process.WaitForExit();
        Assert.True(process.ExitCode == 0, $"dotnet restore must succeed:\n{output}");
    }
}
