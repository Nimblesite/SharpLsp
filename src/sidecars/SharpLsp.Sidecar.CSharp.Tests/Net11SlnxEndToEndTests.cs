using System.Diagnostics;
using MessagePack;
using SharpLsp.Sidecar.Common;

#pragma warning disable CA1515 // Public xUnit discovery type
#pragma warning disable CA2007 // xUnit executes without a synchronization context
#pragma warning disable RS1035 // Real-file writes are intentional for E2E workspace tests

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// Regression test for #621: opening a dot-relative <c>.slnx</c> (<c>./Api.slnx</c>) whose
/// project targets <c>net11.0</c> on a machine with both .NET 10 and .NET 11 SDKs installed
/// must serve hover, diagnostics, and completions rather than silently loading with nothing.
/// </summary>
public sealed class Net11SlnxEndToEndTests
{
    [Fact]
    public async Task Dot_relative_slnx_targeting_net11_serves_hover_diagnostics_and_completion()
    {
        var root = NativePaths.Temp($"slsp-net11-{Guid.NewGuid():N}");
        _ = Directory.CreateDirectory(root);
        try
        {
            var (slnxPath, programPath) = await CreateRestoredNet11SolutionAsync(root);
            var dotRelativeTarget = NativePaths.Join(root, ".", NativePaths.NameOf(slnxPath));

            await using var sidecar = await ExternalSidecar.StartAsync(root);
            Assert.Equal(
                "ok",
                await sidecar.SendAndDeserializeAsync<string>(
                    "workspace/open",
                    MessagePackSerializer.Serialize(dotRelativeTarget)
                )
            );

            // Interaction 1: hover on class Calculator (line 2, char 14).
            var hover = await sidecar.SendAndDeserializeAsync<HoverResult?>(
                "textDocument/hover",
                PositionPayload(programPath, 2, 14)
            );
            Assert.NotNull(hover);
            Assert.Contains("Calculator", hover.Contents, StringComparison.Ordinal);

            // Interaction 2: diagnostics report the intentional CS0029 error (no missing-SDK noise).
            var diagnostics = await sidecar.SendAndDeserializeAsync<List<DiagnosticResult>>(
                "workspace/diagnostics",
                MessagePackSerializer.Serialize(programPath)
            );
            Assert.Contains(diagnostics, d => d.Code == "CS0029");
            Assert.DoesNotContain(diagnostics, d => d.Code == "CS0518");

            // Interaction 3: completion on `calc.` offers `Add`.
            var completions = await sidecar.SendAndDeserializeAsync<List<CompletionItem>>(
                "textDocument/completion",
                PositionPayload(programPath, 6, 44)
            );
            Assert.Contains(completions, item => item.Label == "Add");
        }
        finally
        {
            TryDeleteDirectory(root);
        }
    }

    private static async Task<(string SlnxPath, string ProgramPath)> CreateRestoredNet11SolutionAsync(
        string root
    )
    {
        var apiDir = NativePaths.Join(root, "Api");
        _ = Directory.CreateDirectory(apiDir);
        var csprojPath = NativePaths.Join(apiDir, "Api.csproj");
        var slnxPath = NativePaths.Join(root, "Api.slnx");
        var programPath = NativePaths.Join(apiDir, "Program.cs");

        await File.WriteAllTextAsync(
            csprojPath,
            """
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>net11.0</TargetFramework>
                <ImplicitUsings>enable</ImplicitUsings>
                <Nullable>enable</Nullable>
              </PropertyGroup>
            </Project>
            """
        );
        await File.WriteAllTextAsync(
            slnxPath,
            """
            <Solution>
              <Project Path="Api/Api.csproj" />
            </Solution>
            """
        );
        await File.WriteAllTextAsync(
            programPath,
            """
            namespace Api;

            public sealed class Calculator
            {
                public int Add(int a, int b) => a + b;
                public int Broken() => "not an int";
                public int Use(Calculator calc) => calc.Add(1, 2);
            }
            """
        );

        var (exitCode, output) = RestoreInDirectory(root, slnxPath);
        Assert.True(exitCode == 0, $"dotnet restore failed:\n{output}");
        return (slnxPath, programPath);
    }

    private static (int ExitCode, string Output) RestoreInDirectory(string workingDir, string target)
    {
        var startInfo = new ProcessStartInfo("dotnet")
        {
            WorkingDirectory = workingDir,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        };
        foreach (var key in new[] { "MSBuildSDKsPath", "MSBUILD_EXE_PATH", "DOTNET_MSBUILD_SDK_RESOLVER_SDKS_DIR", "DOTNET_MSBUILD_SDK_RESOLVER_SDKS_VER" })
        {
            _ = startInfo.Environment.Remove(key);
        }
        foreach (var arg in new[] { "restore", target, "--verbosity", "quiet", "--disable-build-servers" })
        {
            startInfo.ArgumentList.Add(arg);
        }
        using var process = Process.Start(startInfo)
            ?? throw new InvalidOperationException("dotnet did not start");
        var stderr = process.StandardError.ReadToEndAsync();
        var stdout = process.StandardOutput.ReadToEnd();
        process.WaitForExit();
        return (process.ExitCode, stdout + stderr.GetAwaiter().GetResult());
    }

    private static byte[] PositionPayload(string filePath, int line, int character)
    {
        return MessagePackSerializer.Serialize(
            new PositionRequest(FilePath: filePath, Line: line, Character: character)
        );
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
