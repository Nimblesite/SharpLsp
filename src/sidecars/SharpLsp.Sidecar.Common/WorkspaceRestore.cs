using System.Collections.Immutable;
using System.Text.Json;
using Serilog;
using SharpLsp.Sidecar.Common.Solutions;
using RestoreFailures = Outcome.Result<
    System.Collections.Generic.IReadOnlyDictionary<string, string>,
    string
>;
using RestoreResult = Outcome.Result<Outcome.Unit, string>;

namespace SharpLsp.Sidecar.Common;

/// <summary>Restore stale SDK inputs before compiler workspace creation. [DIAG-RESTORE]</summary>
public static class WorkspaceRestore
{
    /// <summary>Restore the C# projects in an explicitly selected SDK project or solution.</summary>
    public static async Task<RestoreResult> EnsureTargetAsync(
        SidecarState state,
        string target,
        CancellationToken ct
    )
    {
        return SolutionFileReader.IsSolutionFile(target)
            ? RequireAll(await RestoreSolutionAsync(state, target, [], ct).ConfigureAwait(false))
            : await EnsureProjectsAsync(state, [target], ct).ConfigureAwait(false);
    }

    /// <summary>Restore a Roslyn solution and identify only the projects blocked by failed restores.</summary>
    public static async Task<RestoreFailures> RestoreSolutionAsync(
        SidecarState state,
        string target,
        IReadOnlyList<string> discovered,
        CancellationToken ct
    )
    {
        var read = await SolutionFileReader.ReadAsync(target, ct).ConfigureAwait(false);
        if (read.IsError)
        {
            return RestoreFailures.Failure(!read ?? "Could not read the selected solution.");
        }
        var roots = (+read)
            .Projects.Select(project => project.Path)
            .Where(path =>
                NativePaths.HasExtension(path, ".csproj")
                || NativePaths.HasExtension(path, ".vbproj")
            )
            .ToArray();
        return await RestoreRootsAsync(state, roots, discovered, ct).ConfigureAwait(false);
    }

    /// <summary>
    /// Restore <paramref name="roots"/> and identify only the projects blocked by failed restores;
    /// fails the open only when every root failed. [DIAG-RESTORE]
    /// </summary>
    public static async Task<RestoreFailures> RestoreRootsAsync(
        SidecarState state,
        IReadOnlyList<string> roots,
        IReadOnlyList<string> discovered,
        CancellationToken ct
    )
    {
        var ordered = ProjectLoadOrder.Order(roots, state.ActiveDocument.Value);
        var outcomes = await RestoreOutcomesAsync(state, ordered, ct).ConfigureAwait(false);
        return outcomes.Match(
            failures => WithDiscoveredFailures(ordered, discovered, failures),
            RestoreFailures.Failure
        );
    }

    private static RestoreFailures WithDiscoveredFailures(
        string[] roots,
        IReadOnlyList<string> discovered,
        IReadOnlyDictionary<string, string> failures
    )
    {
        if (roots.Length > 0 && roots.All(failures.ContainsKey))
        {
            return RestoreFailures.Failure(failures.Values.First());
        }
        if (discovered.Count is 0 || failures.Count is 0)
        {
            return new RestoreFailures.Ok<IReadOnlyDictionary<string, string>, string>(failures);
        }
        var (_, dependents) = WithReferences(discovered, ResolvedReferences);
        var blocked = new Dictionary<string, string>(failures, NativePaths.Comparer);
        MarkBlocked(blocked, dependents);
        return new RestoreFailures.Ok<IReadOnlyDictionary<string, string>, string>(blocked);
    }

    /// <summary>Only explicitly opened workspaces opt into this gate; owning-file loads keep their contract.</summary>
    public static async Task<RestoreResult> EnsureProjectsAsync(
        SidecarState state,
        IEnumerable<string> projects,
        CancellationToken ct
    )
    {
        return RequireAll(await RestoreOutcomesAsync(state, projects, ct).ConfigureAwait(false));
    }

    private static RestoreResult RequireAll(RestoreFailures result)
    {
        return result.Match(
            failures =>
                failures.Values.FirstOrDefault() is { } first
                    ? RestoreResult.Failure(first)
                    : new RestoreResult.Ok<Outcome.Unit, string>(Outcome.Unit.Value),
            RestoreResult.Failure
        );
    }

    private static async Task<RestoreFailures> RestoreOutcomesAsync(
        SidecarState state,
        IEnumerable<string> projects,
        CancellationToken ct
    )
    {
        try
        {
            return new RestoreFailures.Ok<IReadOnlyDictionary<string, string>, string>(
                await RestoreProjectsAsync(state, projects, ct).ConfigureAwait(false)
            );
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch (Exception)
        {
            return RestoreFailures.Failure(
                "Could not inspect workspace restore inputs; run dotnet restore manually."
            );
        }
    }

    /// <summary>Most SDK restores run at once: each is its own MSBuild process.</summary>
    private static readonly int ConcurrentRestores = Math.Clamp(Environment.ProcessorCount, 2, 4);

    /// <summary>
    /// Restore stale projects side by side, bounded, and report the first failure in
    /// project order; one failure never abandons the rest. Every referenced project
    /// joins the set and each restore stays within its own project, so no two restores
    /// ever write the same <c>project.assets.json</c>. [PERF-PROGRESSIVE-LOAD]
    /// </summary>
    private static async Task<IReadOnlyDictionary<string, string>> RestoreProjectsAsync(
        SidecarState state,
        IEnumerable<string> projects,
        CancellationToken ct
    )
    {
        var (distinct, _) = WithReferences(projects, ProjectReferences.ReadReferencedProjects);
        var errors = new string?[distinct.Length];
        var bound = new ParallelOptions
        {
            MaxDegreeOfParallelism = ConcurrentRestores,
            CancellationToken = ct,
        };
        var restored = 0;
        await Parallel
            .ForEachAsync(Enumerable.Range(0, distinct.Length), bound, async (at, token) =>
            {
                var result = await EnsureProjectAsync(state, distinct[at], token)
                    .ConfigureAwait(false);
                errors[at] = result.IsError ? !result : null;
                state.Report(
                    "restoring",
                    distinct[at],
                    Interlocked.Increment(ref restored),
                    distinct.Length
                );
            })
            .ConfigureAwait(false);
        var failures = distinct
            .Zip(errors)
            .Where(pair => pair.Second is not null)
            .ToDictionary(pair => pair.First, pair => pair.Second!, NativePaths.Comparer);
        if (failures.Count is 0)
        {
            return failures;
        }
        var (_, dependents) = WithReferences(distinct, ResolvedReferences);
        MarkBlocked(failures, dependents);
        foreach (var failure in failures.Keys)
        {
            state.Report("failed", failure, distinct.Length, distinct.Length);
        }
        return failures;
    }

    /// <summary>Every project once in restore order, and the reverse edges for failed references.</summary>
    private static (string[] Order, Dictionary<string, List<string>> Dependents) WithReferences(
        IEnumerable<string> projects,
        Func<string, IReadOnlyList<string>> references
    )
    {
        var seen = new HashSet<string>(NativePaths.Comparer);
        var order = new List<string>();
        var dependents = new Dictionary<string, List<string>>(NativePaths.Comparer);
        var pending = new Queue<string>(projects);
        while (pending.TryDequeue(out var project))
        {
            if (!seen.Add(project))
            {
                continue;
            }
            order.Add(project);
            foreach (var reference in references(project).Where(Restorable))
            {
                if (!dependents.TryGetValue(reference, out var parents))
                {
                    dependents.Add(reference, parents = []);
                }
                parents.Add(project);
                pending.Enqueue(reference);
            }
        }
        return ([.. order], dependents);
    }

    private static void MarkBlocked(
        Dictionary<string, string> failures,
        Dictionary<string, List<string>> dependents
    )
    {
        var pending = new Queue<string>(failures.Keys);
        while (pending.TryDequeue(out var failed))
        {
            foreach (var blocked in dependents.GetValueOrDefault(failed) ?? [])
            {
                if (
                    failures.TryAdd(
                        blocked,
                        $"Could not restore {blocked} because its reference {failed} failed."
                    )
                )
                {
                    pending.Enqueue(blocked);
                    Log.Warning(
                        "Skipping {Project}: restore of dependency {Dependency} failed",
                        blocked,
                        failed
                    );
                }
            }
        }
    }

    /// <summary>Use SDK-evaluated edges when available, including imports and conditions.</summary>
    private static IReadOnlyList<string> ResolvedReferences(string project)
    {
        try
        {
            using var assets = PackageAssets.ReadDocument(project);
            return
            [
                .. assets
                    .RootElement.GetProperty("project")
                    .GetProperty("restore")
                    .GetProperty("frameworks")
                    .EnumerateObject()
                    .SelectMany(framework =>
                        framework.Value.GetProperty("projectReferences").EnumerateObject()
                    )
                    .Select(reference =>
                        NativePaths.Resolve(NativePaths.DirectoryOf(project), reference.Name)
                    )
                    .Distinct(NativePaths.Comparer),
            ];
        }
        catch (Exception error)
            when (error
                    is IOException
                        or UnauthorizedAccessException
                        or JsonException
                        or KeyNotFoundException
                        or InvalidOperationException
            )
        {
            return ProjectReferences.ReadReferencedProjects(project);
        }
    }

    /// <summary>A referenced SDK project that exists; anything else stays its referrer's concern.</summary>
    private static bool Restorable(string reference)
    {
        return File.Exists(reference)
            && SdkProjectExtensions.Any(extension =>
                NativePaths.HasExtension(reference, extension)
            );
    }

    private static readonly ImmutableArray<string> SdkProjectExtensions =
    [
        ".csproj",
        ".fsproj",
        ".vbproj",
    ];

    /// <summary>NuGet restores only the named project; its references restore as their own entries.</summary>
    private static readonly ImmutableDictionary<string, string> OwnProjectOnly =
        ImmutableDictionary<string, string>.Empty.Add("RestoreRecursive", "false");

    private static async Task<RestoreResult> EnsureProjectAsync(
        SidecarState state,
        string project,
        CancellationToken ct
    )
    {
        if (AssetsCurrent(state, project))
        {
            return new RestoreResult.Ok<Outcome.Unit, string>(Outcome.Unit.Value);
        }
        Log.Information("Restoring stale workspace inputs for {Project}", project);
        _ = state.Restores.Update(restores =>
            restores.SetItem(project, restores.GetValueOrDefault(project) + 1)
        );
        var result = await DotnetRestore
            .RunAsync(project, NativePaths.DirectoryOf(project), OwnProjectOnly, ct)
            .ConfigureAwait(false);
        return CompletedRestore(state, project, result);
    }

    private static bool AssetsCurrent(SidecarState state, string project)
    {
        var assets = NativePaths.Resolve(
            NativePaths.DirectoryOf(project),
            "obj",
            "project.assets.json"
        );
        var packages = PackageAssets.MissingPackages(project);
        if (packages.IsError)
        {
            // NuGet's no-op cache skips corrupt assets; discard only its unreadable output.
            File.Delete(assets);
            return false;
        }
        return File.Exists(assets)
            && packages.Match(missing => missing.Length == 0, _ => false)
            && (
                ProvenStatically(state, project, assets) || WorkspaceRestoreDigest.Matches(project)
            );
    }

    /// <summary>Static inputs older than the restore output they produced. [DIAG-RESTORE]</summary>
    private static bool ProvenStatically(SidecarState state, string project, string assets)
    {
        return File.GetLastWriteTimeUtc(project) <= File.GetLastWriteTimeUtc(assets)
            && WorkspaceRestoreInputs.AreCurrent(state, project, File.GetLastWriteTimeUtc(assets));
    }

    private static RestoreResult CompletedRestore(
        SidecarState state,
        string project,
        RestoreResult result
    )
    {
        Log.Information(
            "Workspace restore completed for {Project}; succeeded {Succeeded}",
            project,
            result.IsOk
        );
        if (result.IsOk)
        {
            return RememberedRestore(state, project, result);
        }
        var detail = result.Match(_ => string.Empty, failure => failure);
        Log.Warning("Package restore failed for {Project}: {Detail}", project, detail);
        return RestoreResult.Failure(
            $"Package restore failed for {project}: {RestoreErrors(detail)}; run dotnet restore manually."
        );
    }

    /// <summary>Longest restore output the failure message quotes when it names no error line.</summary>
    private const int TailLength = 500;

    /// <summary>
    /// Why a restore failed, in the SDK's own words: its distinct <c>error</c> lines
    /// (<c>NU1101: Unable to find package …</c>), else the tail of its output. [DIAG-RESTORE]
    /// </summary>
    private static string RestoreErrors(string detail)
    {
        var errors = detail
            .Split('\n')
            .Select(line => line.Trim())
            .Where(line => line.Contains(" error ", StringComparison.Ordinal))
            .Distinct(StringComparer.Ordinal)
            .ToArray();
        return errors.Length > 0 ? string.Join("; ", errors)
            : detail.Length > TailLength ? detail[^TailLength..].Trim()
            : detail.Trim();
    }

    private static RestoreResult RememberedRestore(
        SidecarState state,
        string project,
        RestoreResult result
    )
    {
        // Successful SDK evaluation proves the complete surviving graph. [DIAG-RESTORE]
        WorkspaceRestoreProof.Record(state, project);
        WorkspaceRestoreDigest.Record(project);
        return result;
    }
}
