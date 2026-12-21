namespace SharpLsp.Sidecar.Common.Solutions;

/// <summary>
/// Orders a solution's projects for progressive loading: the project owning the
/// active editor first, then its transitive <c>&lt;ProjectReference&gt;</c>
/// dependencies, then the remaining projects in declaration order.
/// Implements [PERF-PROGRESSIVE-LOAD].
/// </summary>
public static class ProjectLoadOrder
{
    /// <summary>
    /// Prioritize <paramref name="projects" /> around <paramref name="activeDocumentPath" />
    /// by reading real <c>&lt;ProjectReference&gt;</c> graphs from disk.
    /// </summary>
    public static string[] Order(IReadOnlyList<string> projects, string? activeDocumentPath)
    {
        return Order(projects, activeDocumentPath, ProjectReferences.ReadReferencedProjects);
    }

    /// <summary>
    /// Prioritize <paramref name="projects" /> around <paramref name="activeDocumentPath" />
    /// using <paramref name="referencesOf" /> to follow project references. Always returns
    /// an exact permutation of <paramref name="projects" /> (never adds, drops, or duplicates).
    /// </summary>
    public static string[] Order(
        IReadOnlyList<string> projects,
        string? activeDocumentPath,
        Func<string, IReadOnlyList<string>> referencesOf
    )
    {
        if (projects.Count <= 1 || string.IsNullOrWhiteSpace(activeDocumentPath))
        {
            return [.. projects];
        }

        var owner = OwningProject(projects, activeDocumentPath);
        if (owner is null)
        {
            return [.. projects];
        }

        var byPath = IndexByPath(projects);
        var ordered = CollectClosure(owner, byPath, referencesOf);
        var seen = new HashSet<string>(ordered, NativePaths.Comparer);
        foreach (var project in projects)
        {
            if (seen.Add(project))
            {
                ordered.Add(project);
            }
        }
        return [.. ordered];
    }

    /// <summary>
    /// Deepest project directory containing <paramref name="documentPath" />, or
    /// <see langword="null" /> when no project in <paramref name="projects" /> owns it.
    /// </summary>
    internal static string? OwningProject(IReadOnlyList<string> projects, string documentPath)
    {
        var normalizedDoc = NativePaths.NormalizeFullPath(documentPath);
        string? best = null;
        var bestLength = -1;
        foreach (var project in projects)
        {
            var directory = NativePaths.NormalizeFullPath(NativePaths.DirectoryOf(project));
            if (NativePaths.IsWithin(directory, normalizedDoc) && directory.Length > bestLength)
            {
                best = project;
                bestLength = directory.Length;
            }
        }
        return best;
    }

    private static Dictionary<string, string> IndexByPath(IReadOnlyList<string> projects)
    {
        var index = new Dictionary<string, string>(NativePaths.Comparer);
        foreach (var project in projects)
        {
            _ = index.TryAdd(NativePaths.NormalizeFullPath(project), project);
        }
        return index;
    }

    private static List<string> CollectClosure(
        string owner,
        Dictionary<string, string> byPath,
        Func<string, IReadOnlyList<string>> referencesOf
    )
    {
        var ordered = new List<string> { owner };
        var visited = new HashSet<string>(NativePaths.Comparer) { owner };
        var queue = new Queue<string>();
        queue.Enqueue(owner);
        while (queue.TryDequeue(out var current))
        {
            foreach (var rawRef in referencesOf(current))
            {
                var key = NativePaths.NormalizeFullPath(rawRef);
                if (byPath.TryGetValue(key, out var target) && visited.Add(target))
                {
                    ordered.Add(target);
                    queue.Enqueue(target);
                }
            }
        }
        return ordered;
    }
}
