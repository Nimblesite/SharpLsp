using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

// Reproduces GitHub #636: [LibraryImport] partial methods must not report false
// CS8795 ("Partial method must have an implementation part") when the SDK's
// LibraryImportGenerator produces the implementation at compile time.

#pragma warning disable CA1307 // StringComparison overloads add no value to xUnit assertions
#pragma warning disable CA1515 // Public xUnit discovery type
#pragma warning disable CA2007 // xUnit executes without a synchronization context
#pragma warning disable IDE0058 // Setup calls intentionally ignore their return values
#pragma warning disable RS1035 // Real temp-path use is intentional in this coarse E2E

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// Real MSBuild project using <c>[LibraryImport]</c> (GitHub #636). Verifies
/// the C# sidecar runs the SDK's <c>LibraryImportGenerator</c> so partial
/// P/Invoke declarations and their callers compile cleanly with zero CS8795/CS0103.
/// </summary>
public sealed class LibraryImportGeneratorTests : IDisposable
{
    private const string NativeSource = """
        using System.Runtime.InteropServices;

        namespace InteropApp;

        internal static partial class Native
        {
            [LibraryImport("c", EntryPoint = "getpid")]
            internal static partial int GetPid();
        }
        """;

    private const string CallerSource = """
        namespace InteropApp;

        public static class Caller
        {
            public static int ReadPid() => Native.GetPid();
        }
        """;

    private readonly string _root = NativePaths.Temp($"sharplsp-libimport-{Guid.NewGuid():N}");
    private readonly string _csprojPath;
    private readonly string _nativePath;
    private readonly string _callerPath;

    public LibraryImportGeneratorTests()
    {
        Directory.CreateDirectory(_root);
        const string csproj = """
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>net10.0</TargetFramework>
                <OutputType>Library</OutputType>
                <Nullable>enable</Nullable>
                <AllowUnsafeBlocks>true</AllowUnsafeBlocks>
                <IsAotCompatible>true</IsAotCompatible>
              </PropertyGroup>
            </Project>
            """;
        _csprojPath = NativePaths.Join(_root, "InteropApp.csproj");
        _nativePath = NativePaths.Join(_root, "Native.cs");
        _callerPath = NativePaths.Join(_root, "Caller.cs");
        File.WriteAllText(_csprojPath, csproj);
        File.WriteAllText(_nativePath, NativeSource);
        File.WriteAllText(_callerPath, CallerSource);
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
    public async Task LibraryImport_partial_method_has_no_false_CS8795_or_CS0103()
    {
        using var manager = new WorkspaceManager();
        var opened = await manager.OpenAsync(_csprojPath);
        Assert.True(opened.IsOk, opened.IsError ? !opened : string.Empty);

        var nativeDiags = await manager.GetDiagnosticsAsync(_nativePath);
        Assert.True(nativeDiags.IsOk, nativeDiags.IsError ? !nativeDiags : string.Empty);
        var nativeErrors = (+nativeDiags)
            .Where(d => d.Severity == "Error")
            .Select(d => $"{d.Code}: {d.Message}")
            .ToList();
        Assert.Empty(nativeErrors);

        var callerDiags = await manager.GetDiagnosticsAsync(_callerPath);
        Assert.True(callerDiags.IsOk, callerDiags.IsError ? !callerDiags : string.Empty);
        var callerErrors = (+callerDiags)
            .Where(d => d.Severity == "Error")
            .Select(d => $"{d.Code}: {d.Message}")
            .ToList();
        Assert.Empty(callerErrors);
    }
}
