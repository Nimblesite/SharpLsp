using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.MSBuild;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.Common.Solutions;
using SharpLsp.Sidecar.CSharp.Razor;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Loads a solution or project into Roslyn without ever design-time-building an F# project.
/// </summary>
/// <remarks>
/// Roslyn's <c>MSBuildWorkspace</c> loads every <c>.fsproj</c> it meets, whether a solution
/// lists it or a C# project references it, and loading one is a design-time build. That
/// build writes <c>obj/&lt;cfg&gt;/&lt;tfm&gt;/&lt;Name&gt;.AssemblyInfo.fs</c> while the F#
/// sidecar's own build of the project writes the same file, and the loser fails "being used
/// by another process" (#309 CI). The C# sidecar only ever discarded what it built: it reads
/// an F# project as the DLL <see cref="ProjectReferences.FindOutputAssembly"/> finds.
/// So every F# project reachable from the load is registered up front as an empty
/// placeholder in the <see cref="ProjectMap"/> Roslyn resolves projects through, and Roslyn
/// takes the placeholder instead of building. <see cref="WorkspaceManager"/> then swaps each
/// placeholder for that DLL, exactly as it did the stubs Roslyn used to build.
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-OWNERSHIP].
/// </remarks>
internal static class RoslynProjectLoading
{
    /// <summary>The project files Roslyn itself loads; an <c>.fsproj</c> is the F# sidecar's.</summary>
    private static readonly ImmutableArray<string> RoslynProjects = [".csproj", ".vbproj"];

    /// <summary>Load <paramref name="target"/>, a solution or one project, with no F# built.
    /// <paramref name="projects"/> names the exact entries to load, or <see langword="null"/>
    /// to load what the target lists.</summary>
    internal static async Task<Solution> LoadAsync(
        CSharpState state,
        MSBuildWorkspace workspace,
        string target,
        CancellationToken ct,
        IReadOnlyList<string>? projects = null
    )
    {
        var rawEntries = projects ?? await EntriesAsync(target, ct).ConfigureAwait(false);
        var entries = ProjectLoadOrder.Order(rawEntries, state.ActiveDocument.Value);
        var fsharp = FSharpReachedFrom(entries);
        var loader = new MSBuildProjectLoader(workspace, PropertiesFor(workspace, target));
        var isSolution = SolutionFileReader.IsSolutionFile(target);
        if (isSolution && projects is null && fsharp.Count is 0)
        {
            return await LoadWholeSolutionAsync(
                    state,
                    workspace.CurrentSolution,
                    loader,
                    target,
                    ct
                )
                .ConfigureAwait(false);
        }
        var solution = WithPlaceholders(workspace.CurrentSolution, fsharp);
        return
            isSolution
            && await TryLoadMixedSolutionAsync(state, solution, loader, entries, ct)
                .ConfigureAwait(false)
                is { } batched
            ? batched
            : await LoadEachProjectAsync(state, solution, loader, entries, ct)
                .ConfigureAwait(false);
    }

    private static async Task<Solution?> TryLoadMixedSolutionAsync(
        CSharpState state,
        Solution solution,
        MSBuildProjectLoader loader,
        IReadOnlyList<string> entries,
        CancellationToken ct
    )
    {
        var projects = entries.Where(IsRoslynProject).ToList();
        var infos = await RoslynProjectBatch
            .TryLoadAsync(solution, loader, projects, ct)
            .ConfigureAwait(false);
        if (infos is not { } loaded)
        {
            return null;
        }
        ReportLoaded(state, projects);
        return WithNew(solution, loaded);
    }

    /// <summary>
    /// Load what discovery found: a solution — in one batch where it can — and then the
    /// siblings the same walk met that the solution does not list, so a monorepo solution
    /// that lists one project no longer hides them (#575); with no solution, every
    /// project the walk met. Implements [SHARPLSP-ARCHITECTURE-PROJECTS-DISCOVERY] and
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-LOAD].
    /// </summary>
    internal static async Task<Solution> LoadDiscoveredAsync(
        CSharpState state,
        MSBuildWorkspace workspace,
        string target,
        IReadOnlyList<string> walked,
        IReadOnlyDictionary<string, string>? restoreFailures,
        CancellationToken ct
    )
    {
        if (!SolutionFileReader.IsSolutionFile(target))
        {
            var loadable = LoadableProjects(target, walked, restoreFailures);
            return await LoadAsync(state, workspace, target, ct, loadable).ConfigureAwait(false);
        }
        var listed = await EntriesAsync(target, ct).ConfigureAwait(false);
        var allowed = restoreFailures is { Count: > 0 }
            ? listed.Where(project => !restoreFailures.ContainsKey(project)).ToArray()
            : null;
        var solution = await LoadAsync(state, workspace, target, ct, allowed).ConfigureAwait(false);
        var siblings = SolutionLoader.Siblings(walked, listed);
        IReadOnlyList<string> unlisted = restoreFailures is { Count: > 0 }
            ? siblings.Where(project => !restoreFailures.ContainsKey(project)).ToArray()
            : siblings;
        return unlisted.Count is 0
            ? solution
            : await LoadUnlistedAsync(state, workspace, solution, unlisted, ct)
                .ConfigureAwait(false);
    }

    private static IReadOnlyList<string>? LoadableProjects(
        string target,
        IReadOnlyList<string> walked,
        IReadOnlyDictionary<string, string>? restoreFailures
    )
    {
        return restoreFailures is { Count: > 0 }
                ?
                [
                    .. (walked.Count > 0 ? walked : [target]).Where(project =>
                        !restoreFailures.ContainsKey(project)
                    ),
                ]
            : walked.Count > 0 ? walked
            : null;
    }

    /// <summary>
    /// <paramref name="solution"/> with the <paramref name="unlisted"/> projects beside it,
    /// each linked to the projects it already holds, plus a placeholder per F# project they
    /// reach that it does not hold yet.
    /// </summary>
    private static async Task<Solution> LoadUnlistedAsync(
        CSharpState state,
        MSBuildWorkspace workspace,
        Solution solution,
        IReadOnlyList<string> unlisted,
        CancellationToken ct
    )
    {
        var fsharp = FSharpReachedFrom(unlisted);
        fsharp.ExceptWith(solution.Projects.Select(project => project.FilePath).OfType<string>());
        // Not the solution's: built outside the project, exactly as an adopted owner is, so a
        // running debuggee's locked output and the user's own folders are never written.
        var loader = new MSBuildProjectLoader(workspace, OutsideTheProject(workspace));
        return await LoadEachProjectAsync(
                state,
                WithPlaceholders(solution, fsharp),
                loader,
                unlisted,
                ct
            )
            .ConfigureAwait(false);
    }

    /// <summary>
    /// What loading <paramref name="project"/> adds to <paramref name="solution"/>: its own
    /// info, any reference the solution lacks, and a placeholder per F# project it reaches.
    /// A project the solution holds is linked, never loaded twice.
    /// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING].
    /// </summary>
    internal static async Task<IReadOnlyList<ProjectInfo>> LoadBesideAsync(
        MSBuildWorkspace workspace,
        Solution solution,
        string project,
        CancellationToken ct
    )
    {
        var placeholders = FSharpReachedFrom([project]).Select(Placeholder).ToList();
        var map = ProjectMap.Create(placeholders.Aggregate(solution, (s, p) => s.AddProject(p)));
        var loader = new MSBuildProjectLoader(workspace, OutsideTheProject(workspace));
        var infos = await loader
            .LoadProjectInfoAsync(project, map, cancellationToken: ct)
            .ConfigureAwait(false);
        return [.. placeholders, .. infos];
    }

    /// <summary>
    /// The workspace's properties with <c>$(OutDir)</c> in the sidecar's own scratch folder:
    /// a design-time build creates its output folder, and a project the user never loaded
    /// keeps exactly the output folders they built ([DEBUG-FEATURES-LAUNCH-BUILD]).
    /// </summary>
    private static ImmutableDictionary<string, string> OutsideTheProject(MSBuildWorkspace workspace)
    {
        return workspace.Properties.SetItem(
            "OutDir",
            NativePaths.AsDirectory(NativePaths.Temp("sharplsp-owning-output"))
        );
    }

    /// <summary>
    /// A solution no F# project is reachable from, in ONE batch. Roslyn starts and tears down
    /// a BuildHost process per <c>LoadProjectInfoAsync</c> call, so project-by-project loading
    /// cost NLog's 15 projects 21.5s against 8s batched. Unlisted projects beside it load
    /// afterwards, so they never cost the batch. Nothing here can build an F# project, so the
    /// batch needs no placeholders. Implements [SHARPLSP-ARCHITECTURE-PROJECTS-LOAD].
    /// </summary>
    private static async Task<Solution> LoadWholeSolutionAsync(
        CSharpState state,
        Solution solution,
        MSBuildProjectLoader loader,
        string target,
        CancellationToken ct
    )
    {
        var info = await loader
            .LoadSolutionInfoAsync(target, cancellationToken: ct)
            .ConfigureAwait(false);
        // One batch: every project lands at once. [PERF-PROGRESSIVE-LOAD]
        // A multi-targeting project is one ProjectInfo per framework: count it once.
        var loaded = info
            .Projects.Select(project => project.FilePath)
            .OfType<string>()
            .Distinct(NativePaths.Comparer)
            .ToList();
        ReportLoaded(state, loaded);
        return WithNew(solution, info.Projects);
    }

    private static void ReportLoaded(CSharpState state, List<string> projects)
    {
        foreach (var (project, done) in projects.Select((project, index) => (project, index + 1)))
        {
            state.Report("loaded", project, done, projects.Count);
        }
    }

    /// <summary>
    /// Each Roslyn project of <paramref name="entries"/> in turn, through the map that holds
    /// the F# placeholders: the only public load that takes one, and it takes one project.
    /// </summary>
    private static async Task<Solution> LoadEachProjectAsync(
        CSharpState state,
        Solution solution,
        MSBuildProjectLoader loader,
        IReadOnlyList<string> entries,
        CancellationToken ct
    )
    {
        var map = ProjectMap.Create(solution);
        var roslyn = entries.Where(IsRoslynProject).ToList();
        foreach (var (project, done) in roslyn.Select((project, at) => (project, at + 1)))
        {
            var infos = await loader
                .LoadProjectInfoAsync(project, map, cancellationToken: ct)
                .ConfigureAwait(false);
            solution = WithNew(solution, infos);
            state.Report("loaded", project, done, roslyn.Count);
        }
        return solution;
    }

    /// <summary>Whether <paramref name="path"/> is a project Roslyn loads itself.</summary>
    private static bool IsRoslynProject(string path)
    {
        return RoslynProjects.Any(extension => NativePaths.HasExtension(path, extension))
            && File.Exists(path);
    }

    /// <summary>Every project a solution lists, or the one project asked for.</summary>
    private static async Task<IReadOnlyList<string>> EntriesAsync(
        string target,
        CancellationToken ct
    )
    {
        if (!SolutionFileReader.IsSolutionFile(target))
        {
            return [NativePaths.NormalizeFullPath(target)];
        }

        var read = await SolutionFileReader.ReadAsync(target, ct).ConfigureAwait(false);
        return read.Match(
            model => model.Projects.Select(project => project.Path).ToList(),
            error => throw new InvalidOperationException(error)
        );
    }

    /// <summary>
    /// Every F# project the load can reach: listed by the solution, or referenced by a
    /// project Roslyn loads, however many C# projects deep.
    /// </summary>
    private static HashSet<string> FSharpReachedFrom(IReadOnlyList<string> entries)
    {
        var seen = new HashSet<string>(NativePaths.Comparer);
        var pending = new Queue<string>(entries);
        while (pending.TryDequeue(out var project))
        {
            if (seen.Add(project) && IsRoslynProject(project))
            {
                foreach (var referenced in ProjectReferences.ReadReferencedProjects(project))
                {
                    pending.Enqueue(referenced);
                }
            }
        }
        return [.. seen.Where(path => NativePaths.HasExtension(path, ".fsproj"))];
    }

    /// <summary><paramref name="solution"/> holding one empty placeholder per F# project.</summary>
    private static Solution WithPlaceholders(Solution solution, HashSet<string> fsharp)
    {
        return fsharp.Aggregate(solution, (current, fsproj) =>
            current.AddProject(Placeholder(fsproj))
        );
    }

    /// <summary>
    /// An F# project as Roslyn needs to know it and no more: its path, and the DLL a C#
    /// project references it through. Its language is C# only because Roslyn has no F#.
    /// </summary>
    private static ProjectInfo Placeholder(string fsproj)
    {
        var name = NativePaths.StemOf(fsproj);
        return ProjectInfo.Create(
            ProjectId.CreateNewId(debugName: fsproj),
            VersionStamp.Create(),
            name,
            name,
            LanguageNames.CSharp,
            filePath: fsproj,
            outputFilePath: ProjectReferences.FindOutputAssembly(fsproj)
        );
    }

    /// <summary>
    /// <paramref name="solution"/> with the projects of <paramref name="infos"/> it lacks: a
    /// project loaded as one project's reference comes back again when it is asked for.
    /// </summary>
    internal static Solution WithNew(Solution solution, IEnumerable<ProjectInfo> infos)
    {
        return infos
            .Where(info => solution.GetProject(info.Id) is null)
            .Aggregate(solution, (current, info) =>
                current.AddProject(RazorGenerator.Compatible(info))
            );
    }

    /// <summary>
    /// The workspace's properties, plus <c>$(SolutionDir)</c> for a solution as MSBuild
    /// defines it when building one — some projects depend on it.
    /// </summary>
    private static ImmutableDictionary<string, string> PropertiesFor(
        MSBuildWorkspace workspace,
        string target
    )
    {
        return SolutionFileReader.IsSolutionFile(target)
            ? workspace.Properties.SetItem(
                "SolutionDir",
                NativePaths.AsDirectory(
                    NativePaths.DirectoryOf(NativePaths.NormalizeFullPath(target))
                )
            )
            : workspace.Properties;
    }
}
