using Serilog;
using SharpLsp.Sidecar.Common.Solutions;
using RestoreResult = Outcome.Result<Outcome.Unit, string>;

namespace SharpLsp.Sidecar.Common;

/// <summary>Restore stale SDK inputs before compiler workspace creation. [DIAG-RESTORE]</summary>
public static class WorkspaceRestore
{
    /// <summary>Restore the C# projects in an explicitly selected SDK project or solution.</summary>
    public static async Task<RestoreResult> EnsureTargetAsync(string target, CancellationToken ct)
    {
        if (!SolutionFileReader.IsSolutionFile(target))
        {
            return await EnsureProjectsAsync([target], ct).ConfigureAwait(false);
        }
        var read = await SolutionFileReader.ReadAsync(target, ct).ConfigureAwait(false);
        return read.IsError
            ? RestoreResult.Failure(!read ?? "Could not read the selected solution.")
            : await EnsureProjectsAsync(CSharpProjects(+read), ct).ConfigureAwait(false);
    }

    private static IEnumerable<string> CSharpProjects(SolutionFileModel solution)
    {
        return solution
            .Projects.Where(project => NativePaths.HasExtension(project.Path, ".csproj"))
            .Select(project => project.Path);
    }

    /// <summary>Only explicitly opened workspaces opt into this gate; owning-file loads keep their contract.</summary>
    public static async Task<RestoreResult> EnsureProjectsAsync(
        IEnumerable<string> projects,
        CancellationToken ct
    )
    {
        try
        {
            return await RestoreProjectsAsync(projects, ct).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch (Exception)
        {
            return RestoreResult.Failure(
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
    private static async Task<RestoreResult> RestoreProjectsAsync(
        IEnumerable<string> projects,
        CancellationToken ct
    )
    {
        var distinct = WithReferences(projects);
        var results = new RestoreResult[distinct.Length];
        var bound = new ParallelOptions
        {
            MaxDegreeOfParallelism = ConcurrentRestores,
            CancellationToken = ct,
        };
        var restored = 0;
        await Parallel
            .ForEachAsync(Enumerable.Range(0, distinct.Length), bound, async (at, token) =>
            {
                results[at] = await EnsureProjectAsync(distinct[at], token).ConfigureAwait(false);
                Messages.LoadProgress.Report(
                    "restoring",
                    distinct[at],
                    Interlocked.Increment(ref restored),
                    distinct.Length
                );
            })
            .ConfigureAwait(false);
        return results.FirstOrDefault(result => result.IsError)
            ?? new RestoreResult.Ok<Outcome.Unit, string>(Outcome.Unit.Value);
    }

    /// <summary>The projects, then every project they reference transitively, once each.</summary>
    private static string[] WithReferences(IEnumerable<string> projects)
    {
        var seen = new HashSet<string>(NativePaths.Comparer);
        var order = new List<string>();
        var pending = new Queue<string>(projects);
        while (pending.TryDequeue(out var project))
        {
            if (!seen.Add(project))
            {
                continue;
            }
            order.Add(project);
            foreach (
                var reference in ProjectReferences.ReadReferencedProjects(project).Where(Restorable)
            )
            {
                pending.Enqueue(reference);
            }
        }
        return [.. order];
    }

    /// <summary>A referenced SDK project that exists; anything else stays its referrer's concern.</summary>
    private static bool Restorable(string reference)
    {
        return File.Exists(reference)
            && SdkProjectExtensions.Any(extension =>
                NativePaths.HasExtension(reference, extension)
            );
    }

    private static readonly string[] SdkProjectExtensions = [".csproj", ".fsproj", ".vbproj"];

    /// <summary>NuGet restores only the named project; its references restore as their own entries.</summary>
    private static readonly Dictionary<string, string> OwnProjectOnly = new()
    {
        ["RestoreRecursive"] = "false",
    };

    private static async Task<RestoreResult> EnsureProjectAsync(
        string project,
        CancellationToken ct
    )
    {
        if (AssetsCurrent(project))
        {
            return new RestoreResult.Ok<Outcome.Unit, string>(Outcome.Unit.Value);
        }
        Log.Information("Restoring stale workspace inputs for {Project}", project);
        _ = Restores.AddOrUpdate(project, 1, (_, count) => count + 1);
        var result = await DotnetRestore
            .RunAsync(project, NativePaths.DirectoryOf(project), OwnProjectOnly, ct)
            .ConfigureAwait(false);
        return CompletedRestore(project, result);
    }

    private static readonly System.Collections.Concurrent.ConcurrentDictionary<
        string,
        int
    > Restores = new(NativePaths.Comparer);

    /// <summary>How many times this process ran the SDK restore of <paramref name="project"/>.</summary>
    internal static int RestoresOf(string project)
    {
        return Restores.GetValueOrDefault(project);
    }

    private static bool AssetsCurrent(string project)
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
            && (ProvenStatically(project, assets) || WorkspaceRestoreDigest.Matches(project));
    }

    /// <summary>Static inputs older than the restore output they produced. [DIAG-RESTORE]</summary>
    private static bool ProvenStatically(string project, string assets)
    {
        return File.GetLastWriteTimeUtc(project) <= File.GetLastWriteTimeUtc(assets)
            && WorkspaceRestoreInputs.AreCurrent(project, File.GetLastWriteTimeUtc(assets));
    }

    private static RestoreResult CompletedRestore(string project, RestoreResult result)
    {
        Log.Information(
            "Workspace restore completed for {Project}; succeeded {Succeeded}",
            project,
            result.IsOk
        );
        if (result.IsOk)
        {
            return RememberedRestore(project, result);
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

    private static RestoreResult RememberedRestore(string project, RestoreResult result)
    {
        // Successful SDK evaluation proves the complete surviving graph. [DIAG-RESTORE]
        WorkspaceRestoreProof.Record(project);
        WorkspaceRestoreDigest.Record(project);
        return result;
    }
}
