using System.Diagnostics;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Xml.Linq;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.MSBuild;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

// Implements [SIDECAR-PROCESS-MEMORY]: the C# sidecar bounds its retained
// Roslyn workspaces, pending code-action closures, and GC heap slack.

#pragma warning disable CA1307 // StringComparison overloads add no value to xUnit assertions
#pragma warning disable CA1515 // Public xUnit discovery type
#pragma warning disable CA2007 // xUnit executes without a synchronization context
#pragma warning disable IDE0058 // Setup calls intentionally ignore their return values
#pragma warning disable RS1035 // Real temp-path use is intentional in this coarse E2E

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// Real-project retention proofs for the C# sidecar ([SIDECAR-PROCESS-MEMORY]):
/// reloading disposes the previous <see cref="MSBuildWorkspace"/> and clears
/// stale pending code actions; offered code actions are held up to a fixed number so
/// cursor moves cannot pin historical <see cref="Solution"/> snapshots forever;
/// and the sidecar ships with <c>System.GC.ConserveMemory</c> enabled.
/// </summary>
public sealed class CSharpMemoryRetentionTests : IDisposable
{
    private const string Source = """
        namespace App;

        public class Probe
        {
            public Widget Make() => new Widget();
        }
        """;

    private readonly string _root = NativePaths.Temp($"sharplsp-cs-memory-{Guid.NewGuid():N}");
    private readonly string _csprojPath;
    private readonly string _sourcePath;

    public CSharpMemoryRetentionTests()
    {
        Directory.CreateDirectory(_root);
        const string csproj = """
            <Project Sdk="Microsoft.NET.Sdk">
              <PropertyGroup>
                <TargetFramework>net10.0</TargetFramework>
                <OutputType>Library</OutputType>
                <Nullable>enable</Nullable>
              </PropertyGroup>
            </Project>
            """;
        _csprojPath = NativePaths.Join(_root, "App.csproj");
        _sourcePath = NativePaths.Join(_root, "Probe.cs");
        File.WriteAllText(_csprojPath, csproj);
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
    public async Task Offered_code_actions_stay_resolvable_until_a_bounded_number_of_newer_offers()
    {
        using var manager = await OpenLoadedAsync();

        // Interaction 1 — an offer survives a later listing: the editor lists quick fixes,
        // refactorings and source actions at once and resolves whichever the user picks.
        var first = OkOf(await manager.GetCodeActionsAsync(_sourcePath, 4, 32, 4, 38));
        var firstGenerate = first.First(a => a.Title.Contains("Generate class"));
        var second = OkOf(await manager.GetCodeActionsAsync(_sourcePath, 4, 32, 4, 38));
        var kept = first.Last(a => a.Title.Contains("Generate"));
        Assert.NotEqual(firstGenerate.Id, kept.Id);
        var resolved = await manager.ResolveCodeActionAsync(kept.Id);
        Assert.True(resolved.IsOk, resolved.IsError ? !resolved : string.Empty);
        Assert.NotEmpty((+resolved).DocumentChanges);
        Assert.True(second[0].Id > first[^1].Id, "each listing offers under new ids");

        // Interaction 2 — cursor movement lists forever and resolves nothing: the offers
        // held never pass the limit, however many listings there have been.
        var newest = second;
        while (newest[^1].Id - firstGenerate.Id <= CodeActionResolver.PendingActionLimit)
        {
            newest = OkOf(await manager.GetCodeActionsAsync(_sourcePath, 4, 32, 4, 38));
            Assert.InRange(
                manager.PendingCodeActionCount,
                1,
                CodeActionResolver.PendingActionLimit
            );
        }

        Assert.Equal(CodeActionResolver.PendingActionLimit, manager.PendingCodeActionCount);

        // Interaction 3 — the offer pushed past the limit is forgotten, and says so.
        var stale = await manager.ResolveCodeActionAsync(firstGenerate.Id);
        Assert.True(stale.IsError, "an offer past the limit is forgotten");
        Assert.Equal(CodeActionResolver.StaleActionReason, !stale);

        // Interaction 4 — the newest listing still resolves cleanly.
        var current = await manager.ResolveCodeActionAsync(
            newest.First(a => a.Title.Contains("Generate class")).Id
        );
        Assert.True(current.IsOk, current.IsError ? !current : string.Empty);
        Assert.NotEmpty((+current).DocumentChanges);
    }

    [Fact]
    public async Task Reloading_workspace_disposes_previous_msbuild_workspace_and_clears_pending_actions()
    {
        using var manager = await OpenLoadedAsync();

        // Interaction 1 — capture weak refs to the first workspace/solution and offer a code action.
        var (firstWorkspaceRef, firstSolutionRef) = CaptureWorkspaceAndSolution(manager);
        Assert.True(firstWorkspaceRef.IsAlive, "First MSBuildWorkspace is live");
        Assert.True(firstSolutionRef.IsAlive, "First Solution is live");
        var offered = OkOf(await manager.GetCodeActionsAsync(_sourcePath, 4, 32, 4, 38));
        Assert.NotEmpty(offered);
        var firstAction = offered.First(a => a.Title.Contains("Generate class"));

        // Interaction 2 — reload the workspace; the previous MSBuildWorkspace must be disposed
        // and stale pending actions must be dropped.
        var reloaded = await manager.OpenAsync(_csprojPath);
        Assert.True(reloaded.IsOk, reloaded.IsError ? !reloaded : string.Empty);

        // Interaction 3 — stale pending action from before reload fails with StaleActionReason,
        // and nothing pins the replaced Solution or MSBuildWorkspace.
        var stale = await manager.ResolveCodeActionAsync(firstAction.Id);
        Assert.True(stale.IsError, "Pending code actions from before reload must be cleared");
        Assert.Equal(CodeActionResolver.StaleActionReason, !stale);
        Assert.True(
            await CollectedAsync(firstSolutionRef),
            "Replaced Solution must be eligible for GC"
        );
        Assert.True(
            await CollectedAsync(firstWorkspaceRef),
            "Replaced MSBuildWorkspace must be eligible for GC"
        );
    }

    [Fact]
    public void CSharp_sidecar_project_configures_gc_conserve_memory()
    {
        var csprojPath = FindSidecarCsproj();
        var doc = XDocument.Load(csprojPath);
        var option = doc.Descendants("RuntimeHostConfigurationOption")
            .FirstOrDefault(e => (string?)e.Attribute("Include") == "System.GC.ConserveMemory");
        Assert.NotNull(option);
        var rawValue = (string?)option.Attribute("Value");
        Assert.True(
            int.TryParse(rawValue, out var level) && level >= 5 && level <= 9,
            $"Expected System.GC.ConserveMemory in [5, 9], got '{rawValue}'"
        );
    }

    /// <summary>
    /// Two file-based apps referencing the same .NET reference-pack DLLs must share one
    /// underlying <see cref="AssemblyMetadata"/> instance rather than duplicating
    /// <c>MetadataReader</c>/<c>PEHeader</c> per app (GitHub #661). [SIDECAR-PROCESS-MEMORY]
    /// </summary>
    [Fact]
    public async Task File_based_apps_share_metadata_for_identical_assemblies()
    {
        var first = await ResolveFileBasedAppAsync("AppOne.cs", "Console.WriteLine(1);");
        var second = await ResolveFileBasedAppAsync("AppTwo.cs", "Console.WriteLine(2);");
        Assert.True(first.References.Count > 50, "expected full .NET reference pack");

        var firstByPath = IndexByFilePath(first.References);
        var shared = 0;
        foreach (var reference in second.References)
        {
            if (reference.FilePath is { } path && firstByPath.TryGetValue(path, out var prior))
            {
                Assert.Same(MetadataOf(prior), MetadataOf(reference));
                shared++;
            }
        }

        Assert.True(shared > 50, $"expected >50 shared reference assemblies, got {shared}");
    }

    private async Task<ResolvedFileBasedProject> ResolveFileBasedAppAsync(string name, string code)
    {
        var folder = NativePaths.Join(_root, "filebased");
        Directory.CreateDirectory(folder);
        var path = NativePaths.Join(folder, name);
        File.WriteAllText(path, code);
        var closure = new Closure([new ClosureFile(path, code, true)], [], [], [], []);
        return OkOf(await FileBasedPackageResolver.ResolveAsync(closure, path, 1, default));
    }

    private static Dictionary<string, PortableExecutableReference> IndexByFilePath(
        IReadOnlyList<PortableExecutableReference> references
    )
    {
        var byPath = new Dictionary<string, PortableExecutableReference>(NativePaths.Comparer);
        foreach (var reference in references)
        {
            if (reference.FilePath is { } path)
            {
                byPath[path] = reference;
            }
        }

        return byPath;
    }

    private static Metadata MetadataOf(PortableExecutableReference reference)
    {
        var method = typeof(PortableExecutableReference).GetMethod(
            "GetMetadata",
            BindingFlags.Instance | BindingFlags.NonPublic
        );
        Assert.NotNull(method);
        var metadata = method.Invoke(reference, null) as Metadata;
        Assert.NotNull(metadata);
        return metadata;
    }

    private async Task<WorkspaceManager> OpenLoadedAsync()
    {
        var manager = new WorkspaceManager();
        var opened = await manager.OpenAsync(_csprojPath);
        Assert.True(opened.IsOk, opened.IsError ? !opened : string.Empty);
        return manager;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static (
        WeakReference WorkspaceRef,
        WeakReference SolutionRef
    ) CaptureWorkspaceAndSolution(WorkspaceManager manager)
    {
        var flags = BindingFlags.Instance | BindingFlags.NonPublic;
        var ws = typeof(WorkspaceManager).GetField("_workspace", flags)?.GetValue(manager);
        var sol = typeof(WorkspaceManager).GetField("_solution", flags)?.GetValue(manager);
        return (new WeakReference(ws), new WeakReference(sol));
    }

    /// <summary>
    /// Whether full collections free what <paramref name="handle"/> points at. The reload's
    /// own continuations hold the replaced workspace for a moment after it returns, so the
    /// proof allows them ten seconds to drain; a real leak never drains.
    /// </summary>
    private static async Task<bool> CollectedAsync(WeakReference handle)
    {
        var deadline = Stopwatch.StartNew();
        while (handle.IsAlive && deadline.Elapsed < TimeSpan.FromSeconds(10))
        {
            GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true, compacting: true);
            GC.WaitForPendingFinalizers();
            await Task.Delay(50);
        }

        return !handle.IsAlive;
    }

    private static T OkOf<T>(Outcome.Result<T, string> result)
    {
        Assert.True(result.IsOk, result.IsError ? !result : string.Empty);
        return +result;
    }

    private static string FindSidecarCsproj()
    {
        var dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            var candidate = NativePaths.Join(
                dir,
                "src",
                "sidecars",
                "SharpLsp.Sidecar.CSharp",
                "SharpLsp.Sidecar.CSharp.csproj"
            );
            if (File.Exists(candidate))
            {
                return candidate;
            }

            dir = NativePaths.DirectoryOf(dir);
        }

        throw new InvalidOperationException("Could not locate SharpLsp.Sidecar.CSharp.csproj");
    }
}
