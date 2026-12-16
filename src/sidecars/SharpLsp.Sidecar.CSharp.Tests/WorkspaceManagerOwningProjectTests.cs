using System.Diagnostics;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING]: a C# file that no loaded project compiles
/// answers from the project that owns it. Opening the file in the editor is enough, and the
/// workspace's own projects stay loaded (GitHub #414).
/// </summary>
public sealed class WorkspaceManagerOwningProjectTests : IDisposable
{
    private const string Project = """
        <Project Sdk="Microsoft.NET.Sdk">
          <PropertyGroup>
            <TargetFramework>net10.0</TargetFramework>
          </PropertyGroup>
        </Project>
        """;

    private readonly string _root = NativePaths.Temp($"sharplsp-wm-owning-{Guid.NewGuid():N}");
    private readonly string _home;
    private readonly string _homeSource;
    private readonly string _lone;
    private readonly string _guard;

    public WorkspaceManagerOwningProjectTests()
    {
        _home = Write("Home/Home.csproj", Project);
        _homeSource = Write(
            "Home/Greeter.cs",
            "namespace Home;\n\n/// <summary>Says hello.</summary>\n"
                + "public static class Greeter\n{\n    public static string Hello() => \"hi\";\n}\n"
        );
        _lone = Write("Lone/Lone.csproj", Project);
        _guard = Write(
            "Lone/Guard.cs",
            "namespace Lone;\n\npublic static class Guard\n{\n"
                + "    /// <summary>Throws when the value is null.</summary>\n"
                + "    public static T AgainstNull<T>(T? value) where T : class =>\n"
                + "        value ?? throw new System.ArgumentNullException(nameof(value));\n\n"
                + "    public static int Count = AgainstNull(\"x\").Length;\n}\n"
        );
        Build(_home);
    }

    private static void Build(string project, params string[] arguments)
    {
        var (exitCode, output) = DotnetBuild.Run(project, arguments);
        Assert.True(exitCode == 0, $"dotnet build {project} must succeed:\n{output}");
    }

    /// <summary>
    /// The lines of a detailed build log that say why MSBuild ran a target instead of
    /// skipping it, so an unexpected recompile names the input that changed (GitHub #517).
    /// </summary>
    private static IEnumerable<string> OutOfDateReasons(string log)
    {
        return log.Split('\n')
            .Where(line =>
                line.Contains("newer than", StringComparison.Ordinal)
                || line.Contains("out-of-date", StringComparison.Ordinal)
                || line.Contains("does not exist", StringComparison.Ordinal)
            )
            .Take(40);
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
    public async Task A_file_outside_the_loaded_project_answers_hover_from_the_project_that_owns_it()
    {
        Build(_lone);
        using var manager = await OpenGuardAsync();

        var againstNull = await HoverWithinAsync(manager, _guard, 5, 23);
        Assert.True(
            againstNull is not null,
            $"hover answers in {_guard}, which only Lone.csproj compiles"
        );
        Assert.Contains("AgainstNull", againstNull.Contents, StringComparison.Ordinal);
        Assert.Contains(
            "Throws when the value is null.",
            againstNull.Contents,
            StringComparison.Ordinal
        );

        var length = await HoverWithinAsync(manager, _guard, 8, 47);
        Assert.True(length is not null, "a second symbol answers from the same project");
        Assert.Contains("int", length.Contents, StringComparison.Ordinal);

        // The project the workspace opened still answers: it was never replaced.
        var greeter = await HoverWithinAsync(manager, _homeSource, 3, 20);
        Assert.True(greeter is not null, "the workspace's own file still answers");
        Assert.Contains("Says hello.", greeter.Contents, StringComparison.Ordinal);
    }

    /// <summary>
    /// [DIAG-RESTORE]: opening a file never builds or restores a project the workspace did not
    /// load. An owner never restored, as a fresh clone leaves Serilog, is left exactly as it
    /// is, and the edit says why the file has no project and what to run.
    /// </summary>
    [Fact]
    public async Task A_file_whose_owning_project_was_never_restored_leaves_it_untouched()
    {
        var obj = NativePaths.Join(NativePaths.DirectoryOf(_lone), "obj");
        Assert.False(Directory.Exists(obj), "the owner starts unrestored");
        using var manager = await OpenHomeAsync();

        var opened = await manager.UpdateDocumentTextAsync(
            _guard,
            await File.ReadAllTextAsync(_guard)
        );
        var message = opened.Match(_ => "ok", err => err);
        Assert.Contains("Lone.csproj", message, StringComparison.Ordinal);
        Assert.Contains("dotnet restore", message, StringComparison.Ordinal);
        Assert.False(Directory.Exists(obj), "opening the file restored nothing");

        var hover = await manager.GetHoverAsync(_guard, 5, 23);
        Assert.Null(+hover);
        Assert.False(Directory.Exists(obj), "asking it a question built nothing either");
    }

    /// <summary>
    /// Loading an owner writes nothing a build would: one built for net8.0 of its two
    /// frameworks still has net8.0 output only, so a launch that reads the output folders
    /// still sees what the user built ([DEBUG-FEATURES-LAUNCH-BUILD]).
    /// </summary>
    [Fact]
    public async Task Loading_an_owner_built_for_one_of_its_frameworks_adds_no_output_for_the_other()
    {
        _ = Write(
            "Lone/Lone.csproj",
            Project.Replace(
                "<TargetFramework>net10.0</TargetFramework>",
                "<TargetFrameworks>net8.0;net10.0</TargetFrameworks><LangVersion>latest</LangVersion>",
                StringComparison.Ordinal
            )
        );
        Build(_lone, "--framework", "net8.0");
        var outputs = NativePaths.Join(NativePaths.DirectoryOf(_lone), "bin", "Debug");
        using var manager = await OpenHomeAsync();
        var opened = await manager.UpdateDocumentTextAsync(
            _guard,
            await File.ReadAllTextAsync(_guard)
        );
        Assert.False(opened.IsError, opened.Match(_ => "ok", err => err));

        var length = await HoverWithinAsync(manager, _guard, 8, 47);
        Assert.True(length is not null, $"hover answers in {_guard} from its built owner");
        Assert.Contains("string.Length", length.Contents, StringComparison.Ordinal);
        Assert.Equal(["net8.0"], [.. Directory.GetDirectories(outputs).Select(NativePaths.NameOf)]);
    }

    /// <summary>
    /// A project loaded beside a solution that does not list it (#575) writes nothing a
    /// build would either: its output folders stay exactly as the user built them, so a
    /// running debuggee's locked output is never touched ([DEBUG-FEATURES-LAUNCH-BUILD],
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-DISCOVERY]).
    /// </summary>
    [Fact]
    public async Task A_project_beside_a_solution_loads_without_adding_output()
    {
        _ = Write(
            "Lone/Lone.csproj",
            Project.Replace(
                "<TargetFramework>net10.0</TargetFramework>",
                "<TargetFrameworks>net8.0;net10.0</TargetFrameworks><LangVersion>latest</LangVersion>",
                StringComparison.Ordinal
            )
        );
        _ = Write(
            "Home.slnx",
            "<Solution>\n  <Project Path=\"Home/Home.csproj\" />\n</Solution>\n"
        );
        Build(_lone, "--framework", "net8.0");
        var outputs = NativePaths.Join(NativePaths.DirectoryOf(_lone), "bin", "Debug");
        using var manager = new WorkspaceManager();
        var open = await manager.OpenAsync(_root);
        Assert.False(open.IsError, open.Match(_ => "ok", err => err));

        var length = await HoverWithinAsync(manager, _guard, 8, 47);
        Assert.True(length is not null, $"hover answers in {_guard} from the unlisted project");
        Assert.Contains("string.Length", length.Contents, StringComparison.Ordinal);
        Assert.Equal(["net8.0"], [.. Directory.GetDirectories(outputs).Select(NativePaths.NameOf)]);
    }

    /// <summary>
    /// A project nested inside a project the solution lists is that project's fixture, not a
    /// sibling the solution hid: it is not loaded on open, while a true sibling still is.
    /// Loading every project file in the tree cost a design-time build per test fixture and
    /// put fixture symbols into the workspace. It is still adopted once one of its files
    /// is opened ([SHARPLSP-ARCHITECTURE-PROJECTS-DISCOVERY],
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING]).
    /// </summary>
    [Fact]
    public async Task A_project_nested_inside_a_listed_project_is_not_loaded_until_opened()
    {
        _ = Write(
            "Home/Home.csproj",
            Project.Replace(
                "</PropertyGroup>",
                "</PropertyGroup><ItemGroup><Compile Remove=\"Fixtures/**\" /></ItemGroup>",
                StringComparison.Ordinal
            )
        );
        var fixture = Write("Home/Fixtures/Sample/Sample.csproj", Project);
        var probe = Write(
            "Home/Fixtures/Sample/Probe.cs",
            "namespace Sample;\n\n/// <summary>Only a fixture.</summary>\n"
                + "public static class Probe\n{\n    public static int One() => 1;\n}\n"
        );
        _ = Write(
            "Home.slnx",
            "<Solution>\n  <Project Path=\"Home/Home.csproj\" />\n</Solution>\n"
        );
        Build(_home);
        Build(_lone);
        Build(fixture);
        using var manager = new WorkspaceManager();
        var open = await manager.OpenAsync(_root);
        Assert.False(open.IsError, open.Match(_ => "ok", err => err));

        // Interaction 1 — the listed project and its true sibling both loaded on open.
        var greeter = await manager.GetHoverAsync(_homeSource, 3, 20);
        Assert.Contains("Says hello.", (+greeter)?.Contents ?? "", StringComparison.Ordinal);
        var sibling = await manager.GetHoverAsync(_guard, 5, 23);
        Assert.Contains("AgainstNull", (+sibling)?.Contents ?? "", StringComparison.Ordinal);

        // Interaction 2 — the fixture nested inside the listed project did not.
        var closed = await manager.GetHoverAsync(probe, 3, 20);
        Assert.False(closed.IsError, closed.Match(_ => "ok", err => err));
        Assert.Null(+closed);

        // Interaction 3 — opening one of its files adopts it, as any owner is adopted.
        var opened = await manager.UpdateDocumentTextAsync(
            probe,
            await File.ReadAllTextAsync(probe)
        );
        Assert.False(opened.IsError, opened.Match(_ => "ok", err => err));
        var adopted = await HoverWithinAsync(manager, probe, 3, 20);
        Assert.True(adopted is not null, "the fixture answers once its file is opened");
        Assert.Contains("Only a fixture.", adopted.Contents, StringComparison.Ordinal);
        Assert.Contains("Probe", adopted.Contents, StringComparison.Ordinal);
    }

    /// <summary>
    /// Adopting an owner leaves its <c>obj</c> exactly as the user's build wrote it. The file
    /// arrives spelled through a link to the folder the user built in: one file, two
    /// spellings, as a Windows editor spells the drive <c>d:</c> where the build said <c>D:</c>.
    /// A design-time build under the second spelling rewrote
    /// <c>GeneratedMSBuildEditorConfig.editorconfig</c>, a <c>CoreCompile</c> input whose
    /// <c>ProjectDir</c> follows the spelling, so the user's next build recompiled the project
    /// ([DEBUG-FEATURES-LAUNCH-BUILD], [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING]).
    /// </summary>
    [Fact]
    public async Task Adopting_an_owner_through_a_second_spelling_keeps_the_users_build_incremental()
    {
        Build(_lone);
        var library = NativePaths.Join(
            NativePaths.DirectoryOf(_lone),
            "bin",
            "Debug",
            "net10.0",
            "Lone.dll"
        );
        var built = File.GetLastWriteTimeUtc(library);
        var link = NativePaths.Temp($"sharplsp-wm-owning-link-{Guid.NewGuid():N}");
        _ = Directory.CreateSymbolicLink(link, _root);
        try
        {
            var guard = NativePaths.Join(link, "Lone", "Guard.cs");
            using var manager = await OpenHomeAsync();
            var opened = await manager.UpdateDocumentTextAsync(
                guard,
                await File.ReadAllTextAsync(guard)
            );
            Assert.False(opened.IsError, opened.Match(_ => "ok", err => err));

            var hover = await HoverWithinAsync(manager, guard, 5, 23);
            Assert.True(hover is not null, "the owner answers through the second spelling");
            Assert.Contains("AgainstNull", hover.Contents, StringComparison.Ordinal);

            var (exitCode, detail) = DotnetBuild.Run(_lone, "-verbosity:detailed");
            Assert.True(exitCode == 0, $"dotnet build {_lone} must succeed:\n{detail}");
            var rebuilt = File.GetLastWriteTimeUtc(library);
            Assert.True(
                built == rebuilt,
                $"the user's next build stays incremental (built {built:O}, then {rebuilt:O}):\n"
                    + string.Join('\n', OutOfDateReasons(detail))
            );
        }
        finally
        {
            Directory.Delete(link);
        }
    }

    /// <summary>
    /// In a folder with no C# project, a file a restored project above it owns compiles as
    /// that project (#470), while a file that declares itself a file-based app (<c>#:</c>
    /// directives, a shebang) stays one even there.
    /// </summary>
    [Fact]
    public async Task A_projectless_folder_opens_a_files_owner_but_keeps_file_based_apps()
    {
        _ = Write(
            "Apps/Shared.cs",
            "namespace Apps;\n\n/// <summary>Shared by the app.</summary>\n"
                + "public static class Shared\n{\n    public static int Value => 1;\n}\n"
        );
        Build(Write("Apps/Apps.csproj", Project));
        var owned = Write(
            "Apps/Loose/Owned.cs",
            "namespace Apps;\n\npublic static class Owned\n{\n"
                + "    public static int Total => Shared.Value;\n}\n"
        );
        var tool = Write(
            "Apps/Loose/Tool.cs",
            "#!/usr/bin/env dotnet\n#:property LangVersion=preview\n"
                + "var local = 2;\nSystem.Console.WriteLine(local + Apps.Shared.Value);\n"
        );
        var folder = NativePaths.DirectoryOf(owned);

        // The owned file answers from Apps.csproj: Shared resolves, with its docs.
        using (var manager = new WorkspaceManager())
        {
            Assert.False((await manager.OpenAsync(folder)).IsError);
            var opened = await manager.UpdateDocumentTextAsync(
                owned,
                await File.ReadAllTextAsync(owned)
            );
            Assert.False(opened.IsError, opened.Match(_ => "ok", err => err));
            var shared = await HoverWithinAsync(manager, owned, 4, 32);
            Assert.True(shared is not null, "Shared resolves through the owning project");
            Assert.Contains("Shared by the app.", shared.Contents, StringComparison.Ordinal);
        }

        // The file-based app stays one: its own local answers, the project's type does not.
        using (var manager = new WorkspaceManager())
        {
            Assert.False((await manager.OpenAsync(folder)).IsError);
            var opened = await manager.UpdateDocumentTextAsync(
                tool,
                await File.ReadAllTextAsync(tool)
            );
            Assert.False(opened.IsError, opened.Match(_ => "ok", err => err));
            var local = await HoverWithinAsync(manager, tool, 2, 5);
            Assert.True(local is not null, "the file-based app compiles on its own");
            Assert.Contains("int", local.Contents, StringComparison.Ordinal);
            var project = await manager.GetHoverAsync(tool, 3, 41);
            Assert.Null(+project);
        }
    }

    /// <summary>
    /// With no C# workspace, the host opens the first <c>.cs</c> document by its own path. One
    /// a restored project owns opens that project, so its unopened neighbours compile too and
    /// a later project's source loads beside it (#470). One that declares itself a file-based
    /// app, or whose project was never restored, opens alone. [SCRIPT-CONE] [DIAG-RESTORE]
    /// </summary>
    [Fact]
    public async Task Opening_a_source_file_first_loads_the_project_that_owns_it()
    {
        var wrong = Write(
            "Home/Closed.cs",
            "namespace Home;\n\npublic static class Closed\n{\n"
                + "    public static int Answer => \"wrong\";\n}\n"
        );
        Build(_lone);
        var tool = Write(
            "Home/Tool.cs",
            "#:property LangVersion=preview\nvar local = 2;\nSystem.Console.WriteLine(local);\n"
        );

        // Interaction 1 — the owned file opens its project: its closed neighbour reports.
        using (var manager = new WorkspaceManager())
        {
            AssertOk(await manager.OpenAsync(_homeSource));
            var closed = +await manager.GetDiagnosticsAsync(wrong);
            Assert.NotNull(closed);
            Assert.Contains(closed, IsWrongType);
            var greeter = await HoverWithinAsync(manager, _homeSource, 3, 20);
            Assert.Contains("Says hello.", greeter?.Contents ?? "", StringComparison.Ordinal);

            // Interaction 2 — a second project's source loads beside the first.
            AssertOk(
                await manager.UpdateDocumentTextAsync(_guard, await File.ReadAllTextAsync(_guard))
            );
            var guard = await HoverWithinAsync(manager, _guard, 5, 23);
            Assert.Contains("AgainstNull", guard?.Contents ?? "", StringComparison.Ordinal);
            Assert.Contains(+await manager.GetDiagnosticsAsync(wrong) ?? [], IsWrongType);
        }

        // Interaction 3 — a file-based app in the same folder stays one.
        using (var manager = new WorkspaceManager())
        {
            AssertOk(await manager.OpenAsync(tool));
            var local = await HoverWithinAsync(manager, tool, 1, 5);
            Assert.Contains("int", local?.Contents ?? "", StringComparison.Ordinal);
            Assert.True((await manager.GetDiagnosticsAsync(wrong)).IsError, "no project loaded");
        }

        // Interaction 4 — a project never restored is left untouched, and the file still answers.
        Directory.Delete(NativePaths.Join(NativePaths.DirectoryOf(_lone), "obj"), true);
        using (var manager = new WorkspaceManager())
        {
            AssertOk(await manager.OpenAsync(_guard));
            var guard = await HoverWithinAsync(manager, _guard, 5, 23);
            Assert.Contains("AgainstNull", guard?.Contents ?? "", StringComparison.Ordinal);
            var obj = NativePaths.Join(NativePaths.DirectoryOf(_lone), "obj");
            Assert.False(Directory.Exists(obj), "opening the file restored nothing");
        }
    }

    private static bool IsWrongType(DiagnosticResult item)
    {
        return item.Code == "CS0029";
    }

    private static void AssertOk(Outcome.Result<Outcome.Unit, string> result)
    {
        Assert.False(result.IsError, result.Match(_ => "ok", err => err));
    }

    /// <summary>A manager on the Home project, which never compiles Guard.cs.</summary>
    private async Task<WorkspaceManager> OpenHomeAsync()
    {
        var manager = new WorkspaceManager();
        var open = await manager.OpenAsync(_home);
        Assert.False(open.IsError, open.Match(_ => "ok", err => err));
        return manager;
    }

    /// <summary>A manager on the Home project, with Guard.cs, which Home never compiles, opened.</summary>
    private async Task<WorkspaceManager> OpenGuardAsync()
    {
        var manager = await OpenHomeAsync();
        var opened = await manager.UpdateDocumentTextAsync(
            _guard,
            await File.ReadAllTextAsync(_guard)
        );
        Assert.False(opened.IsError, opened.Match(_ => "ok", err => err));
        return manager;
    }

    /// <summary>
    /// The hover at (<paramref name="line"/>, <paramref name="character"/>), polled until it
    /// answers or a minute passes: the owning project loads in the background.
    /// </summary>
    private static async Task<HoverResult?> HoverWithinAsync(
        WorkspaceManager manager,
        string file,
        int line,
        int character
    )
    {
        var clock = Stopwatch.StartNew();
        while (clock.Elapsed < TimeSpan.FromSeconds(60))
        {
            var hover = await manager.GetHoverAsync(file, line, character);
            Assert.False(hover.IsError, hover.Match(_ => "ok", err => err));
            if (+hover is { } answer)
            {
                return answer;
            }
            await Task.Delay(250);
        }
        return null;
    }

    private string Write(string relative, string text)
    {
        var path = NativePaths.Join(_root, relative);
        _ = Directory.CreateDirectory(NativePaths.DirectoryOf(path));
        File.WriteAllText(path, text);
        return path;
    }
}
