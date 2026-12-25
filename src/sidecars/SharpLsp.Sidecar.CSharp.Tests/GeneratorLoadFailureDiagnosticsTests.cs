using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

// CA1515: xunit requires public test classes. RS1035: real filesystem and real
// dotnet restore are intentional — the repo mandates real files, not mocks.

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// A source generator the sidecar cannot load must never disappear silently (#636,
/// [DIAG-CATEGORIES-ANALYZER]). Roslyn returns no generators from an assembly built
/// against a newer compiler, so the code they write is missing from the compilation:
/// the command-line build is clean while the editor says every partial member lacks
/// its implementation part. Proven on three real projects with the same sources. One
/// references three assemblies built against a newer Roslyn, a generator alone, a
/// generator beside an analyzer and an analyzer alone: each is one project-level
/// CS9057 warning, and the errors only a missing generator explains are withheld
/// while every other error stays. One references no such assembly, and one references a file that is no
/// assembly at all, which fails in the command-line build too: in both, the same
/// partial members are the real errors they are.
/// </summary>
public sealed class GeneratorLoadFailureDiagnosticsTests : IDisposable
{
    /// <summary>The compiler's code for a partial method with no implementation part.</summary>
    private const string UnwrittenMethod = "CS8795";

    /// <summary>The compiler's code for a partial property with no implementation part.</summary>
    private const string UnwrittenProperty = "CS9248";

    /// <summary>The compiler's code for a partial constructor or event with no implementation part.</summary>
    private const string UnwrittenMember = "CS9275";

    /// <summary>Every missing implementation part in the sources, in code order.</summary>
    private static readonly string[] Unwritten =
    [
        UnwrittenMethod,
        UnwrittenProperty,
        UnwrittenMember,
        UnwrittenMember,
    ];

    /// <summary>The one error in the sources that no generator could explain.</summary>
    private const string WrongType = "CS0029";

    /// <summary>A newer SDK's assembly that holds a generator and nothing else.</summary>
    private const string Generator = "NewerSdk.Generators.dll";

    /// <summary>A newer SDK's assembly that holds a generator beside an analyzer.</summary>
    private const string Interop = "NewerSdk.Interop.dll";

    /// <summary>A newer SDK's assembly that holds an analyzer and no generator.</summary>
    private const string Analyzers = "NewerSdk.Analyzers.dll";

    /// <summary>A file that is not an assembly, which no compiler loads.</summary>
    private const string Bogus = "Bogus.dll";

    private const string Plain = """
        <Project Sdk="Microsoft.NET.Sdk">
          <PropertyGroup>
            <TargetFramework>net10.0</TargetFramework>
            <OutputType>Library</OutputType>
            <Nullable>enable</Nullable>
          </PropertyGroup>
        </Project>
        """;

    private const string Skewed = """
        <Project Sdk="Microsoft.NET.Sdk">
          <PropertyGroup>
            <TargetFramework>net10.0</TargetFramework>
            <OutputType>Library</OutputType>
            <Nullable>enable</Nullable>
          </PropertyGroup>
          <ItemGroup>
            <Analyzer Include="generators/NewerSdk.Generators.dll" />
            <Analyzer Include="generators/NewerSdk.Interop.dll" />
            <Analyzer Include="generators/NewerSdk.Analyzers.dll" />
          </ItemGroup>
        </Project>
        """;

    private const string Broken = """
        <Project Sdk="Microsoft.NET.Sdk">
          <PropertyGroup>
            <TargetFramework>net10.0</TargetFramework>
            <OutputType>Library</OutputType>
            <Nullable>enable</Nullable>
          </PropertyGroup>
          <ItemGroup>
            <Analyzer Include="Bogus.dll" />
          </ItemGroup>
        </Project>
        """;

    private const string NativeSource = """
        namespace InteropApp;

        internal static partial class Native
        {
            internal static partial int GetPid();

            internal static partial string Name { get; }
        }

        internal partial class Session
        {
            internal partial Session();

            internal partial event System.EventHandler Closed;
        }
        """;

    private const string CallerSource = """
        namespace InteropApp;

        public static class Caller
        {
            public static int ReadPid() => Native.GetPid();

            public static int Wrong() => "text";
        }
        """;

    /// <summary>A source generator, as Roslyn finds one in an assembly.</summary>
    private const string AGenerator = """
        [Microsoft.CodeAnalysis.Generator]
        public sealed class WritesImplementationParts { }
        """;

    /// <summary>An analyzer, as Roslyn finds one in an assembly.</summary>
    private const string AnAnalyzer = """
        [Microsoft.CodeAnalysis.Diagnostics.DiagnosticAnalyzer("C#")]
        public sealed class FindsMisuse { }
        """;

    /// <summary>How a failure names the compiler the assembly was built against.</summary>
    private const string NewerCompiler =
        $"references compiler version '{FabricatedAssembly.NewerVersion}', newer than the running compiler version '";

    /// <summary>What a failure says was lost.</summary>
    private const string NotRun = "; its analyzers and source generators were not run.";

    /// <summary>What a failure says the project is no longer told.</summary>
    private const string NotTold =
        "The code its generators write is missing, so this project is not told when a partial member has no implementation part.";

    private readonly ProjectlessWorkspaceFixture _files = new("generator-load");

    public void Dispose()
    {
        _files.Dispose();
    }

    [Fact]
    public async Task Generators_built_for_a_newer_compiler_are_reported_and_their_unwritten_parts_are_not_errors()
    {
        var project = Project("Skewed", Skewed);
        var generators = NativePaths.Join(_files.Root, "Skewed", "generators");
        _ = Directory.CreateDirectory(generators);
        await WriteNewerSdkAssemblyAsync(generators, Generator, AGenerator);
        await WriteNewerSdkAssemblyAsync(generators, Interop, AGenerator + AnAnalyzer);
        await WriteNewerSdkAssemblyAsync(generators, Analyzers, AnAnalyzer);
        using var manager = await OpenAsync(project.Path);

        // A lost generator is never silent: the project reports the SDK build's own code
        // once for each assembly, at the project, with both compiler versions, and says
        // what the project is no longer told.
        var atProject = await ProjectlessWorkspaceFixture.ProjectDiagnosticsAsync(
            manager,
            project.Path
        );
        var failures = atProject.Where(diagnostic => diagnostic.Code == "CS9057").ToList();
        Assert.Equal(3, failures.Count);
        Assert.All(failures, failure =>
        {
            Assert.Equal("Warning", failure.Severity);
            Assert.True(NativePaths.AreEqual(project.Path, failure.FilePath), failure.FilePath);
            Assert.Equal((0, 0, 0, 0), Range(failure));
            Assert.Contains(NewerCompiler, failure.Message, StringComparison.Ordinal);
            Assert.Contains(NotRun, failure.Message, StringComparison.Ordinal);
        });
        var alone = Assert.Single(failures, failure => Names(failure, Generator));
        var beside = Assert.Single(failures, failure => Names(failure, Interop));
        Assert.EndsWith($"{NotRun} {NotTold}", alone.Message, StringComparison.Ordinal);
        Assert.EndsWith($"{NotRun} {NotTold}", beside.Message, StringComparison.Ordinal);

        // An assembly with no generator lost none: its failure does not say so.
        var analyzers = Assert.Single(failures, failure => Names(failure, Analyzers));
        Assert.EndsWith(NotRun, analyzers.Message, StringComparison.Ordinal);
        Assert.DoesNotContain(NotTold, analyzers.Message, StringComparison.Ordinal);
        Assert.DoesNotContain(atProject, diagnostic => diagnostic.Code == "CS8032");

        // What only the lost generators could have written is not called an error.
        var native = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, project.Native);
        Assert.Empty(Errors(native));
        Assert.DoesNotContain(native, diagnostic => diagnostic.Code == "CS9057");

        // Every other error stays: the project is not excused wholesale.
        var caller = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, project.Caller);
        Assert.Equal([WrongType], Errors(caller));

        // A second pull answers the same, each failure still reported once.
        var again = await ProjectlessWorkspaceFixture.ProjectDiagnosticsAsync(
            manager,
            project.Path
        );
        Assert.Equal(
            failures.Select(failure => failure.Message).Order(StringComparer.Ordinal),
            again
                .Where(diagnostic => diagnostic.Code == "CS9057")
                .Select(failure => failure.Message)
                .Order(StringComparer.Ordinal)
        );
        Assert.Empty(
            Errors(await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, project.Native))
        );
    }

    [Fact]
    public async Task A_load_failure_the_build_shares_excuses_no_partial_member()
    {
        var project = Project("Broken", Broken);
        _ = _files.Write(NativePaths.Join("Broken", Bogus), "this is not a managed assembly");
        using var manager = await OpenAsync(project.Path);

        // No compiler loads the file, so the build lacks its generators as well: the
        // failure is reported, and it does not say the project is told any less.
        var atProject = await ProjectlessWorkspaceFixture.ProjectDiagnosticsAsync(
            manager,
            project.Path
        );
        var failure = Assert.Single(atProject, diagnostic => diagnostic.Code == "CS8032");
        Assert.True(Names(failure, Bogus), failure.Message);
        Assert.Contains(
            "Its analyzers and source generators were not run.",
            failure.Message,
            StringComparison.Ordinal
        );
        Assert.DoesNotContain(NotTold, failure.Message, StringComparison.Ordinal);
        Assert.DoesNotContain(atProject, diagnostic => diagnostic.Code == "CS9057");

        var native = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, project.Native);
        Assert.Equal(Unwritten, Errors(native));
        var caller = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, project.Caller);
        Assert.Equal([WrongType], Errors(caller));
    }

    [Fact]
    public async Task Without_a_lost_generator_a_partial_member_with_no_implementation_part_is_an_error()
    {
        var project = Project("Plain", Plain);
        using var manager = await OpenAsync(project.Path);

        var atProject = await ProjectlessWorkspaceFixture.ProjectDiagnosticsAsync(
            manager,
            project.Path
        );
        Assert.DoesNotContain(atProject, diagnostic => diagnostic.Code is "CS9057" or "CS8032");

        var native = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, project.Native);
        Assert.Equal(Unwritten, Errors(native));
        var method = Assert.Single(native, diagnostic => diagnostic.Code == UnwrittenMethod);
        Assert.Equal(4, method.StartLine);
        Assert.Contains("GetPid", method.Message, StringComparison.Ordinal);
        var property = Assert.Single(native, diagnostic => diagnostic.Code == UnwrittenProperty);
        Assert.Equal(6, property.StartLine);
        Assert.Contains("Name", property.Message, StringComparison.Ordinal);
        Assert.Equal(
            [11, 13],
            native
                .Where(diagnostic => diagnostic.Code == UnwrittenMember)
                .Select(diagnostic => diagnostic.StartLine)
                .Order()
        );

        var caller = await ProjectlessWorkspaceFixture.DiagnosticsAsync(manager, project.Caller);
        Assert.Equal([WrongType], Errors(caller));
    }

    /// <summary>One project on disk, restored: its file and its two sources.</summary>
    private (string Path, string Native, string Caller) Project(string name, string csproj)
    {
        var path = _files.Write(NativePaths.Join(name, $"{name}.csproj"), csproj);
        var native = _files.Write(NativePaths.Join(name, "Native.cs"), NativeSource);
        var caller = _files.Write(NativePaths.Join(name, "Caller.cs"), CallerSource);
        return (path, native, caller);
    }

    private static async Task<WorkspaceManager> OpenAsync(string project)
    {
        var (exitCode, output) = DotnetBuild.Restore(project);
        Assert.True(exitCode == 0, $"dotnet restore must succeed: {output}");
        var manager = new WorkspaceManager();
        var opened = await ProjectlessWorkspaceFixture.OpenAsync(manager, project);
        Assert.False(opened.IsError, opened.Match(_ => "ok", error => error));
        return manager;
    }

    /// <summary>
    /// Write an assembly as a newer SDK ships it: real, declaring <paramref name="types"/>,
    /// built against a <c>Microsoft.CodeAnalysis</c> newer than any running.
    /// </summary>
    private static Task WriteNewerSdkAssemblyAsync(string folder, string file, string types)
    {
        var image = FabricatedAssembly.Emit(
            FabricatedAssembly.Compile(
                NativePaths.StemOf(file),
                $$"""
                namespace NewerSdk
                {
                    {{types}}
                }
                """,
                [FabricatedAssembly.NewerRoslyn().ToMetadataReference()]
            )
        );
        return File.WriteAllBytesAsync(NativePaths.Join(folder, file), image);
    }

    /// <summary>Whether the failure is about the assembly file <paramref name="name"/>.</summary>
    private static bool Names(DiagnosticResult failure, string name)
    {
        return failure.Message.Contains(name, StringComparison.Ordinal);
    }

    /// <summary>The codes of the errors among <paramref name="diagnostics"/>, in order.</summary>
    private static List<string> Errors(IEnumerable<DiagnosticResult> diagnostics)
    {
        return
        [
            .. diagnostics
                .Where(diagnostic => diagnostic.Severity == "Error")
                .Select(diagnostic => diagnostic.Code)
                .Order(StringComparer.Ordinal),
        ];
    }

    private static (int, int, int, int) Range(DiagnosticResult diagnostic)
    {
        return (
            diagnostic.StartLine,
            diagnostic.StartCharacter,
            diagnostic.EndLine,
            diagnostic.EndCharacter
        );
    }
}
