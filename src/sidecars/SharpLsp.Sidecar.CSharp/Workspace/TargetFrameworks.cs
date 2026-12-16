using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Text;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// The target-framework dimension of a loaded solution. <c>MSBuildWorkspace</c>
/// loads one Roslyn project per framework of a multi-targeted project, named
/// <c>Name(tfm)</c> and in <c>&lt;TargetFrameworks&gt;</c> order, so one source
/// file is one document PER framework. Requests answer from the ACTIVE one: the
/// user's choice, else the first. Implements [NETFX-PROJECTS-CSHARP] and [NETFX-CONTEXT].
/// </summary>
internal static class TargetFrameworks
{
    /// <summary>
    /// The framework of a per-framework project; null for a single-target one.
    /// <c>MSBuildWorkspace</c> appends <c>(tfm)</c> to the project FILE's stem, so only a
    /// suffix past that stem is a framework: a single-target <c>Utility(net48).csproj</c>
    /// is named <c>Utility(net48)</c> and has none.
    /// </summary>
    internal static string? FrameworkOf(Project project)
    {
        var name = project.Name;
        var stem = project.FilePath is null ? name : NativePaths.StemOf(project.FilePath);
        return
            name.Length > stem.Length + 2
            && name.StartsWith(stem, StringComparison.Ordinal)
            && name[stem.Length] == '('
            && name.EndsWith(')')
            ? name[(stem.Length + 1)..^1]
            : null;
    }

    /// <summary>The per-framework projects built from <paramref name="project"/>'s file, in load order.</summary>
    internal static IEnumerable<Project> ContextsOf(
        PathIdentity paths,
        Solution solution,
        Project project
    )
    {
        return solution.Projects.Where(candidate =>
            FrameworkOf(candidate) is not null
            && paths.AreEqual(candidate.FilePath, project.FilePath)
        );
    }

    /// <summary>The framework a project file answers from: the chosen one, else its first.</summary>
    internal static string? ActiveFramework(Solution solution, Project project, CSharpState state)
    {
        return
            project.FilePath is not null
            && state.ActiveFrameworks.Value.TryGetValue(project.FilePath, out var framework)
            ? framework
            : ContextsOf(state.Paths, solution, project).Select(FrameworkOf).FirstOrDefault();
    }

    /// <summary>True for a single-target project, or the active framework's project.</summary>
    internal static bool IsActive(Solution solution, Project project, CSharpState state)
    {
        return FrameworkOf(project) is not { } framework
            || framework == ActiveFramework(solution, project, state);
    }

    /// <summary>The document at <paramref name="filePath"/> in its project's active framework.</summary>
    internal static Document? FindActiveDocument(
        Solution solution,
        string filePath,
        CSharpState state
    )
    {
        return FindActive(
            solution,
            SolutionPaths.DocumentsAt(state.Paths, solution, filePath),
            state
        );
    }

    /// <summary>
    /// The additional document (a Razor file) at <paramref name="filePath"/> in its project's
    /// active framework. [RAZOR-ARCHITECTURE-DOCUMENTS]
    /// </summary>
    internal static TextDocument? FindActiveAdditionalDocument(
        Solution solution,
        string filePath,
        CSharpState state
    )
    {
        return FindActive(
            solution,
            SolutionPaths.AdditionalDocumentsAt(state.Paths, solution, filePath),
            state
        );
    }

    private static T? FindActive<T>(Solution solution, IEnumerable<T> documents, CSharpState state)
        where T : TextDocument
    {
        var candidates = documents.ToList();
        return candidates.Find(document => IsActive(solution, document.Project, state))
            ?? candidates.FirstOrDefault();
    }

    /// <summary>
    /// <paramref name="text"/> applied to EVERY framework's copy of the additional document
    /// (a Razor file) at <paramref name="filePath"/>. [RAZOR-ARCHITECTURE-DOCUMENTS]
    /// </summary>
    internal static Solution WithAdditionalTextInEveryContext(
        PathIdentity paths,
        Solution solution,
        string filePath,
        SourceText text
    )
    {
        return SolutionPaths
            .AdditionalDocumentsAt(paths, solution, filePath)
            .Select(document => document.Id)
            .ToList()
            .Aggregate(solution, (current, id) => current.WithAdditionalDocumentText(id, text));
    }

    /// <summary>
    /// <paramref name="text"/> applied to EVERY framework's copy of the document:
    /// an edit that reached only one context would leave the others stale.
    /// </summary>
    internal static Solution WithTextInEveryContext(
        Solution solution,
        Document document,
        SourceText text
    )
    {
        return document.FilePath is null
            ? solution.WithDocumentText(document.Id, text)
            : solution
                .GetDocumentIdsWithFilePath(document.FilePath)
                .Aggregate(solution, (current, id) => current.WithDocumentText(id, text));
    }
}
