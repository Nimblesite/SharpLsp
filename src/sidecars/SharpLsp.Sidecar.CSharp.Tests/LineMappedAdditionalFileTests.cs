using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Text;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Razor;
using SharpLsp.Sidecar.CSharp.Workspace;

#pragma warning disable CA1515 // Public xUnit discovery type
#pragma warning disable CA2007 // xUnit executes without a synchronization context
#pragma warning disable RS1035 // Real-file writes are intentional for real .slnx/.csproj E2E tests

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// TDD tests for #619: generic C# features for non-Razor <c>AdditionalFiles</c> (such as
/// NetWasm.UI <c>.nwui</c>) mapped by source-generator <c>#line</c> directives, without
/// depending on the Razor compiler.
/// </summary>
public sealed class LineMappedAdditionalFileTests
{
    private const string ClassicTemplate =
        "<p>{service.Format(count)}</p>\n@code {\n    public int count = 1;\n}\n";

    [Fact]
    public async Task Non_razor_additional_file_projects_from_classic_line_directives_without_checksum()
    {
        var nwuiPath = AdhocRazorProject.PathOf("Counter.nwui");
        var generated = ClassicGeneratedSource(nwuiPath);
        using var workspace = new AdhocWorkspace();
        var project = AdhocRazorProject.Create(
            workspace,
            [(nwuiPath, ClassicTemplate)],
            generated: [("Counter.nwui.g.cs", generated)]
        );
        var nwui = AdhocRazorProject.Additional(project, nwuiPath);

        var projection = await RazorProjection.ForRazorAsync(nwui, default);

        Assert.NotNull(projection);
        Assert.Equal(nwuiPath, projection.RazorPath);
        Assert.Equal("Counter.nwui.g.cs", projection.Generated.HintName);

        // `service.Format(count)` sits on line 0 at columns 4..25, padded with 4 spaces in generated.
        var exprPos = projection.ToGenerated(new LinePosition(0, 12));
        Assert.Equal(12, exprPos?.Character);

        // `public int count = 1;` sits on line 2 at columns 4..25.
        var codePos = projection.ToGenerated(new LinePosition(2, 15));
        Assert.Equal(15, codePos?.Character);

        // Reverse lookup from the generated document finds the .nwui projection too.
        var reverse = await RazorProjection.ForGeneratedAsync(projection.Generated, default);
        Assert.NotNull(reverse);
        Assert.Equal(nwuiPath, reverse.RazorPath);
    }

    [Fact]
    public async Task Real_source_generator_nwui_additional_file_gets_full_csharp_intelligence()
    {
        var root = NativePaths.Temp($"slsp-nwui-{Guid.NewGuid():N}");
        _ = Directory.CreateDirectory(root);
        try
        {
            var layout = await CreateNwuiSolutionAsync(root);
            using var manager = new WorkspaceManager();
            var opened = await ProjectlessWorkspaceFixture.OpenAsync(manager, layout.SlnxPath);
            Assert.False(opened.IsError, opened.Match(_ => "ok", error => error));

            await AssertHoverCompletionAndNavigationAsync(manager, layout);
            await AssertRenameAndLiveDiagnosticsAsync(manager, layout);
        }
        finally
        {
            TryDeleteDirectory(root);
        }
    }

    private static async Task AssertHoverCompletionAndNavigationAsync(
        WorkspaceManager manager,
        NwuiLayout layout
    )
    {
        // Line 0: "<p>{service.Format(count)}</p>" — `Format` at col 12, `service.` at col 12.
        var hover = await manager.GetHoverAsync(layout.NwuiPath, 0, 12);
        Assert.False(hover.IsError, hover.Match(_ => "ok", error => error));
        Assert.NotNull(+hover);
        Assert.Contains("Format", (+hover)!.Contents, StringComparison.Ordinal);

        var completions = await manager.GetCompletionsAsync(layout.NwuiPath, 0, 12);
        Assert.False(completions.IsError, completions.Match(_ => "ok", error => error));
        Assert.Contains(+completions, item => item.Label == "Format");

        var defs = await manager.GetDefinitionAsync(layout.NwuiPath, 0, 12);
        Assert.False(defs.IsError, defs.Match(_ => "ok", error => error));
        Assert.Contains((+defs).Locations, loc =>
            NativePaths.AreEqual(loc.FilePath, layout.ServicePath)
        );

        var refs = await manager.GetReferencesAsync(
            layout.ServicePath,
            4,
            21,
            includeDeclaration: false
        );
        Assert.False(refs.IsError, refs.Match(_ => "ok", error => error));
        Assert.Contains((+refs).Locations, loc =>
            NativePaths.AreEqual(loc.FilePath, layout.NwuiPath)
        );
        Assert.DoesNotContain((+refs).Locations, loc =>
            loc.FilePath.EndsWith(".g.cs", StringComparison.OrdinalIgnoreCase)
        );
    }

    private static async Task AssertRenameAndLiveDiagnosticsAsync(
        WorkspaceManager manager,
        NwuiLayout layout
    )
    {
        var rename = await manager.RenameAsync(layout.NwuiPath, 0, 12, "Describe");
        Assert.False(rename.IsError, rename.Match(_ => "ok", error => error));
        Assert.Contains((+rename).DocumentChanges, edit =>
            NativePaths.AreEqual(edit.FilePath, layout.ServicePath)
        );
        Assert.Contains((+rename).DocumentChanges, edit =>
            NativePaths.AreEqual(edit.FilePath, layout.NwuiPath)
        );

        // Initial template has an intentional CS0029 (`public int broken = "bad";` on line 3).
        var initialDiags = await manager.GetDiagnosticsAsync(layout.NwuiPath);
        Assert.False(initialDiags.IsError, initialDiags.Match(_ => "ok", error => error));
        Assert.Contains(+initialDiags, d => d.Code == "CS0029" && d.StartLine == 3);

        // Live edit fixes the error; diagnostics clear immediately.
        var fixedText = layout.InitialNwui.Replace("\"bad\"", "42", StringComparison.Ordinal);
        var updated = await manager.UpdateDocumentTextAsync(layout.NwuiPath, fixedText);
        Assert.False(updated.IsError, updated.Match(_ => "ok", error => error));

        var afterDiags = await manager.GetDiagnosticsAsync(layout.NwuiPath);
        Assert.False(afterDiags.IsError, afterDiags.Match(_ => "ok", error => error));
        Assert.DoesNotContain(+afterDiags, d => d.Code == "CS0029");
    }

    private static string ClassicGeneratedSource(string nwuiPath)
    {
        return $$"""
            #line hidden
            public partial class Counter
            {
                private readonly GreetingService service = new();
                public string Render()
                {
                    return
            #line 1 "{{nwuiPath}}"
                service.Format(count)
            #line hidden
                    ;
                }
            #line 3 "{{nwuiPath}}"
                public int count = 1;
            #line hidden
            }
            """;
    }

    private sealed record NwuiLayout(
        string SlnxPath,
        string NwuiPath,
        string ServicePath,
        string InitialNwui
    );

    private static async Task<NwuiLayout> CreateNwuiSolutionAsync(string root)
    {
        var genDir = NativePaths.Join(root, "NwuiGen");
        var appDir = NativePaths.Join(root, "App");
        _ = Directory.CreateDirectory(genDir);
        _ = Directory.CreateDirectory(appDir);

        await WriteGeneratorProjectAsync(genDir);
        var layout = await WriteAppProjectAsync(root, appDir);

        var (exitCode, output) = DotnetBuild.Run(layout.SlnxPath);
        Assert.True(exitCode == 0 || output.Contains("CS0029", StringComparison.Ordinal), output);
        return layout;
    }

    private static async Task WriteGeneratorProjectAsync(string genDir)
    {
        await File.WriteAllTextAsync(
            NativePaths.Join(genDir, "NwuiGen.csproj"),
            """
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>netstandard2.0</TargetFramework>
                <LangVersion>latest</LangVersion>
                <EnforceExtendedAnalyzerRules>true</EnforceExtendedAnalyzerRules>
              </PropertyGroup>
              <ItemGroup>
                <PackageReference Include="Microsoft.CodeAnalysis.CSharp" Version="4.14.0" PrivateAssets="all" />
              </ItemGroup>
            </Project>
            """
        );
        await File.WriteAllTextAsync(
            NativePaths.Join(genDir, "NwuiGenerator.cs"),
            GeneratorSource()
        );
    }

    private static async Task<NwuiLayout> WriteAppProjectAsync(string root, string appDir)
    {
        var slnxPath = NativePaths.Join(root, "NwuiApp.slnx");
        var servicePath = NativePaths.Join(appDir, "GreetingService.cs");
        var nwuiPath = NativePaths.Join(appDir, "Counter.nwui");
        const string initialNwui =
            "<p>{service.Format(count)}</p>\n@code {\n    public int count = 1;\n    public int broken = \"bad\";\n}\n";

        await File.WriteAllTextAsync(
            NativePaths.Join(appDir, "App.csproj"),
            """
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>net10.0</TargetFramework>
                <Nullable>enable</Nullable>
              </PropertyGroup>
              <ItemGroup>
                <AdditionalFiles Include="Counter.nwui" />
                <ProjectReference Include="..\NwuiGen\NwuiGen.csproj" OutputItemType="Analyzer" ReferenceOutputAssembly="false" />
              </ItemGroup>
            </Project>
            """
        );
        await File.WriteAllTextAsync(
            servicePath,
            """
            namespace App;

            public sealed class GreetingService
            {
                public string Format(int value) => value.ToString();
            }
            """
        );
        await File.WriteAllTextAsync(nwuiPath, initialNwui);
        await File.WriteAllTextAsync(
            slnxPath,
            """
            <Solution>
              <Project Path="App/App.csproj" />
            </Solution>
            """
        );
        return new NwuiLayout(slnxPath, nwuiPath, servicePath, initialNwui);
    }

    private static string GeneratorSource()
    {
        return """
            using System;
            using System.Text;
            using Microsoft.CodeAnalysis;

            namespace NwuiGen;

            [Generator]
            public sealed class NwuiGenerator : IIncrementalGenerator
            {
                public void Initialize(IncrementalGeneratorInitializationContext context)
                {
                    var templates = context.AdditionalTextsProvider
                        .Where(file => file.Path.EndsWith(".nwui", StringComparison.OrdinalIgnoreCase));
                    context.RegisterSourceOutput(templates, (spc, file) =>
                    {
                        var text = file.GetText(spc.CancellationToken)?.ToString() ?? "";
                        var lines = text.Split('\n');
                        var sb = new StringBuilder();
                        sb.AppendLine("#line hidden");
                        sb.AppendLine("namespace App;");
                        sb.AppendLine("public partial class Counter");
                        sb.AppendLine("{");
                        sb.AppendLine("    private readonly GreetingService service = new();");
                        sb.AppendLine("    public string Render()");
                        sb.AppendLine("    {");
                        sb.AppendLine("        return");
                        if (lines.Length > 0)
                        {
                            var start = lines[0].IndexOf('{');
                            var end = lines[0].IndexOf('}');
                            if (start >= 0 && end > start)
                            {
                                var expr = lines[0].Substring(start + 1, end - start - 1);
                                sb.AppendLine($"#line 1 \"{file.Path}\"");
                                sb.AppendLine(new string(' ', start + 1) + expr);
                                sb.AppendLine("#line hidden");
                            }
                        }
                        sb.AppendLine("        ;");
                        sb.AppendLine("    }");
                        for (var i = 2; i < lines.Length; i++)
                        {
                            var line = lines[i].TrimEnd('\r');
                            if (line.Trim() == "}") break;
                            sb.AppendLine($"#line {i + 1} \"{file.Path}\"");
                            sb.AppendLine(line);
                            sb.AppendLine("#line hidden");
                        }
                        sb.AppendLine("}");
                        spc.AddSource("Counter.nwui.g.cs", sb.ToString());
                    });
                }
            }
            """;
    }

    private static void TryDeleteDirectory(string path)
    {
        try
        {
            if (Directory.Exists(path))
            {
                Directory.Delete(path, recursive: true);
            }
        }
        catch (IOException) { }
    }
}
