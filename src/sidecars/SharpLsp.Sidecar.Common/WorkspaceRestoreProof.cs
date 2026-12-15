using System.Collections.Immutable;
using SharpLsp.Sidecar.Common.Solutions;

namespace SharpLsp.Sidecar.Common;

/// <summary>Inherited inputs last proven for each project graph. [DIAG-RESTORE]</summary>
internal static class WorkspaceRestoreProof
{
    internal static bool AreCurrent(SidecarState state, string project)
    {
        return Graph(project)
            .All(member =>
                !state.ProvenInputs.Value.TryGetValue(member, out var inputs)
                || inputs.All(File.Exists)
            );
    }

    internal static void Record(SidecarState state, string project)
    {
        foreach (var member in Graph(project))
        {
            var inputs = NativePaths.RestoreAncestorFiles(member).ToImmutableArray();
            _ = state.ProvenInputs.Update(proven => proven.SetItem(member, inputs));
        }
    }

    /// <summary><paramref name="project"/> and every project it reaches, each once.</summary>
    private static IEnumerable<string> Graph(string project)
    {
        var visited = new HashSet<string>(NativePaths.Comparer);
        var pending = new Queue<string>([project]);
        while (pending.TryDequeue(out var next))
        {
            if (visited.Add(next))
            {
                yield return next;
                ProjectReferences.ReadReferencedProjects(next).ToList().ForEach(pending.Enqueue);
            }
        }
    }
}
