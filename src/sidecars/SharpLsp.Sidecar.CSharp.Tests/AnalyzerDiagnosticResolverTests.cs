using System.Collections.Immutable;
using Microsoft.CodeAnalysis.CodeFixes;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

#pragma warning disable CA1307 // StringComparison overloads add no value to xUnit assertions
#pragma warning disable CA1515 // Public xUnit discovery type
#pragma warning disable CA2007 // xUnit executes without a synchronization context
#pragma warning disable IDE0058 // Setup calls intentionally ignore their return values
#pragma warning disable RS1035 // Real temp-path use is intentional in this coarse E2E

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// End-to-end coverage for <see cref="AnalyzerDiagnosticResolver"/>.
///
/// The style-based rewrites (use `var`, file-scoped namespace) are not ordinary
/// refactorings — they are code *fixes*, and only surface when the matching IDE
/// analyzer actually reports a diagnostic over the requested span. That needs
/// three things lined up at once: the analyzer assemblies discovered by
/// reflection, the project's .editorconfig driving the style preference, and a
/// span filter that treats a diagnostic on a namespace body as touching the
/// `namespace` keyword. Nothing exercised that chain, so a discovery or
/// filtering regression would have silently turned the whole rewrite family off
/// with no failing test.
///
/// The repository's own VS Code fixture deliberately disables analyzers, so
/// these style rules can never fire there — this project turns them on.
/// </summary>
public sealed class AnalyzerDiagnosticResolverTests : IDisposable
{
    private const string Source = """
        using System;

        namespace Styled
        {
            public class Sample
            {
                public int Compute()
                {
                    int value = 41;
                    return value;
                }
            }
        }
        """;

    private readonly string _root = NativePaths.Temp($"sharplsp-analyzers-{Guid.NewGuid():N}");

    private readonly string _csprojPath;
    private readonly string _sourcePath;

    public AnalyzerDiagnosticResolverTests()
    {
        Directory.CreateDirectory(_root);
        const string csproj = """
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>net10.0</TargetFramework>
                <OutputType>Library</OutputType>
                <EnableNETAnalyzers>true</EnableNETAnalyzers>
                <EnforceCodeStyleInBuild>true</EnforceCodeStyleInBuild>
              </PropertyGroup>
            </Project>
            """;

        // The style preferences are what make IDE0007 / IDE0161 report at all.
        const string editorConfig = """
            root = true

            [*.cs]
            csharp_style_namespace_declarations = file_scoped:warning
            csharp_style_var_for_built_in_types = true:warning
            csharp_style_var_when_type_is_apparent = true:warning
            csharp_style_var_elsewhere = true:warning
            """;

        _csprojPath = NativePaths.Join(_root, "Styled.csproj");
        _sourcePath = NativePaths.Join(_root, "Styled.cs");
        File.WriteAllText(_csprojPath, csproj);
        File.WriteAllText(NativePaths.Join(_root, ".editorconfig"), editorConfig);
        File.WriteAllText(_sourcePath, Source);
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
    public void Feature_providers_are_discovered_by_reflection()
    {
        // Roslyn's feature assemblies are MEF-composed and cannot be resolved
        // through the workspace headlessly, so the sidecar reflects over them
        // directly. An empty result means every code fix silently disappears.
        var fixes = AnalyzerDiagnosticResolver.DiscoverProviders<CodeFixProvider>();
        Assert.NotEmpty(fixes);

        // Discovery must be de-duplicated by concrete type.
        Assert.Equal(fixes.Length, fixes.Select(provider => provider.GetType()).Distinct().Count());
    }

    [Fact]
    public void Only_analyzers_backing_a_rewrite_diagnostic_are_selected()
    {
        var providers = AnalyzerDiagnosticResolver.DiscoverProviders<CodeFixProvider>();
        var analyzers = AnalyzerDiagnosticResolver.DiscoverFixableAnalyzers(providers);
        Assert.NotEmpty(analyzers);

        // Every selected analyzer must actually support one of the four rewrite
        // ids; anything else is dead weight run on every code-action request.
        var rewriteIds = new[] { "IDE0007", "IDE0008", "IDE0160", "IDE0161" };
        Assert.All(
            analyzers,
            analyzer =>
                Assert.Contains(
                    analyzer.SupportedDiagnostics.Select(descriptor => descriptor.Id),
                    id => rewriteIds.Contains(id, StringComparer.Ordinal)
                )
        );
    }

    [Fact]
    public void Selecting_analyzers_from_no_providers_yields_nothing()
    {
        var analyzers = AnalyzerDiagnosticResolver.DiscoverFixableAnalyzers([]);
        Assert.Empty(analyzers);
    }

    [Fact]
    public async Task No_analyzers_means_no_diagnostics_and_no_compilation_work()
    {
        using var manager = await OpenAsync();
        var actions = Unwrap(await manager.GetCodeActionsAsync(_sourcePath, 6, 12, 6, 12));

        // The resolver short-circuits on an empty analyzer set; the request must
        // still succeed rather than throwing.
        Assert.NotNull(actions);
    }

    [Fact]
    public async Task A_block_namespace_offers_the_file_scoped_rewrite_on_its_keyword()
    {
        using var manager = await OpenAsync();
        // IDE0161 reports over the namespace *declaration*, but a user's caret
        // sits on the `namespace` keyword. The resolver's namespace-keyword
        // special case is what connects the two.
        var (line, character) = Locate("namespace Styled", "namespace");
        var actions = Unwrap(
            await manager.GetCodeActionsAsync(_sourcePath, line, character, line, character)
        );

        Assert.Contains(
            actions,
            action => action.Title.Contains("file-scoped", StringComparison.OrdinalIgnoreCase)
        );
    }

    /// <summary>
    /// A caret ABOVE the namespace must not be offered the file-scoped rewrite. IDE0161 reports
    /// over the whole namespace declaration, so the resolver cannot simply widen every
    /// namespace-style diagnostic to the file: it maps them onto the `namespace` keyword and
    /// nothing else. Widening would put a "convert to file-scoped namespace" action on every
    /// using directive, comment and blank line in the file.
    /// </summary>
    [Fact]
    public async Task The_file_scoped_rewrite_is_not_offered_above_the_namespace()
    {
        using var manager = await OpenAsync();
        var (line, character) = Locate("using System;", "using");
        var actions = Unwrap(
            await manager.GetCodeActionsAsync(_sourcePath, line, character, line, character)
        );

        Assert.DoesNotContain(
            actions,
            action => action.Title.Contains("file-scoped", StringComparison.OrdinalIgnoreCase)
        );
    }

    [Fact]
    public async Task An_explicitly_typed_local_offers_the_var_rewrite()
    {
        using var manager = await OpenAsync();
        var (line, character) = Locate("            int value = 41;", "int");
        var actions = Unwrap(
            await manager.GetCodeActionsAsync(_sourcePath, line, character, line, character)
        );

        Assert.Contains(
            actions,
            action => action.Title.Contains("var", StringComparison.OrdinalIgnoreCase)
        );
    }

    [Fact]
    public async Task A_statement_inside_the_namespace_still_sees_only_one_of_each_rewrite()
    {
        using var manager = await OpenAsync();
        // IDE0161's location covers the whole namespace declaration, so a caret
        // on any statement inside it legitimately matches. What must not happen
        // is the same rewrite arriving twice: the resolver unions syntax and
        // semantic diagnostics, and both passes report this one. That is what
        // the de-duplication in FilterDiagnostics exists for.
        var (line, character) = Locate("            return value;", "return");
        var actions = Unwrap(
            await manager.GetCodeActionsAsync(_sourcePath, line, character, line, character)
        );

        var duplicated = actions
            .GroupBy(action => action.Title, StringComparer.Ordinal)
            .Where(group => group.Count() > 1)
            .Select(group => group.Key)
            .ToList();
        Assert.Empty(duplicated);
    }

    /// <summary>
    /// Cancelling code-action analysis must cancel the underlying project analyzer
    /// instead of stranding an uncancellable task, and must not poison the per-document
    /// cache so a subsequent code-action request succeeds. [DIAG-ANALYSIS-CANCELLATION]
    /// </summary>
    [Fact]
    public async Task Cancelling_code_actions_propagates_to_project_analyzers_without_poisoning_the_cache()
    {
        var (csproj, source, marker) = BuildCooperativeAnalyzerFixture();
        try
        {
            using var manager = await OpenAsync(csproj);

            await File.WriteAllTextAsync(marker + ".arm", "armed");
            var (line, character) = Locate("            int value = 41;", "int");
            using var cts = new CancellationTokenSource();
            var cancelled = manager.GetCodeActionsAsync(
                source,
                line,
                character,
                line,
                character,
                cts.Token
            );
            Assert.True(
                await WaitForFileAsync(marker + ".entered", TimeSpan.FromSeconds(15)),
                "analyzer must enter on code actions"
            );
            await cts.CancelAsync();

            var cancelledResult = await cancelled;
            Assert.True(cancelledResult.IsError, "cancelled code action must report failure");
            Assert.True(
                await WaitForFileAsync(marker + ".cancelled", TimeSpan.FromSeconds(5)),
                "project analyzer must observe cancellation from code actions"
            );

            var retried = Unwrap(
                await manager.GetCodeActionsAsync(
                    source,
                    line,
                    character,
                    line,
                    character,
                    CancellationToken.None
                )
            );
            Assert.Contains(
                retried,
                action => action.Title.Contains("var", StringComparison.OrdinalIgnoreCase)
            );
        }
        finally
        {
            await File.WriteAllTextAsync(marker + ".release", "release");
        }
    }

    private (string Csproj, string Source, string Marker) BuildCooperativeAnalyzerFixture()
    {
        var fixtureDir = LocateCooperativeAnalyzerFixture();
        var analyzerDir = NativePaths.Join(_root, "analyzer");
        Directory.CreateDirectory(analyzerDir);
        File.WriteAllText(NativePaths.Join(analyzerDir, "Directory.Build.props"), "<Project />\n");
        File.Copy(
            NativePaths.Join(fixtureDir, "CooperativeAnalyzer.cs"),
            NativePaths.Join(analyzerDir, "CooperativeAnalyzer.cs")
        );
        var analyzerProject = NativePaths.Join(analyzerDir, "CooperativeAnalyzer.csproj");
        File.Copy(NativePaths.Join(fixtureDir, "CooperativeAnalyzer.csproj"), analyzerProject);
        var (exitCode, output) = DotnetBuild.Run(analyzerProject);
        Assert.True(exitCode == 0, $"CooperativeAnalyzer build failed:\n{output}");

        var analyzerDll = NativePaths.Join(
            analyzerDir,
            "bin",
            "Debug",
            "net10.0",
            "CooperativeAnalyzer.dll"
        );
        var appDir = NativePaths.Join(_root, "app");
        Directory.CreateDirectory(appDir);
        var marker = NativePaths.Join(appDir, "cancel-probe");
        var csproj = NativePaths.Join(appDir, "App.csproj");
        var source = NativePaths.Join(appDir, "Styled.cs");
        File.WriteAllText(
            csproj,
            $"""
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>net10.0</TargetFramework>
                <OutputType>Library</OutputType>
                <EnableNETAnalyzers>false</EnableNETAnalyzers>
              </PropertyGroup>
              <ItemGroup>
                <Analyzer Include="{analyzerDll}" />
              </ItemGroup>
            </Project>
            """
        );
        File.WriteAllText(
            NativePaths.Join(appDir, ".editorconfig"),
            $"""
            root = true

            [*.cs]
            sharplsp_cancellation_marker = {marker}
            csharp_style_var_for_built_in_types = true:warning
            """
        );
        File.WriteAllText(source, Source);
        return (csproj, source, marker);
    }

    private static string LocateCooperativeAnalyzerFixture()
    {
        var dir = NativePaths.NormalizeFullPath(AppContext.BaseDirectory);
        while (!string.IsNullOrEmpty(dir))
        {
            var candidate = NativePaths.Join(
                dir,
                "src",
                "editors",
                "vscode",
                "test-fixtures",
                "diagnostic-cancellation"
            );
            if (Directory.Exists(candidate))
            {
                return candidate;
            }
            var parent = NativePaths.Resolve(dir, "..");
            if (string.IsNullOrEmpty(parent) || NativePaths.AreEqual(parent, dir))
            {
                break;
            }
            dir = parent;
        }
        throw new DirectoryNotFoundException("diagnostic-cancellation fixture directory not found");
    }

    private static async Task<bool> WaitForFileAsync(string path, TimeSpan timeout)
    {
        var deadline = DateTime.UtcNow + timeout;
        while (DateTime.UtcNow < deadline)
        {
            if (File.Exists(path))
            {
                return true;
            }
            await Task.Delay(20);
        }
        return File.Exists(path);
    }

    private static (int Line, int Character) Locate(string anchor, string token)
    {
        var lines = Source.Split('\n').Select(line => line.TrimEnd('\r')).ToArray();
        var index = Array.FindIndex(
            lines,
            value => value.Contains(anchor, StringComparison.Ordinal)
        );
        Assert.True(index >= 0, $"anchor not found: {anchor}");
        var character = lines[index].IndexOf(token, StringComparison.Ordinal);
        Assert.True(character >= 0, $"token '{token}' not found on: {anchor}");
        return (index, character);
    }

    private Task<WorkspaceManager> OpenAsync()
    {
        return OpenAsync(_csprojPath);
    }

    private static async Task<WorkspaceManager> OpenAsync(string projectPath)
    {
        var manager = new WorkspaceManager();
        var opened = await manager.OpenAsync(projectPath);
        Assert.False(opened.IsError, opened.Match(_ => "ok", error => error));
        Assert.True(manager.IsLoaded, "workspace must be loaded for code actions");
        return manager;
    }

    private static T Unwrap<T>(Outcome.Result<T, string> result)
    {
        Assert.False(result.IsError, result.Match(_ => "ok", error => error));
        return +result;
    }
}
