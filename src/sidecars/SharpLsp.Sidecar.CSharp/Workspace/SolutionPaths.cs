using Microsoft.CodeAnalysis;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Path-keyed lookups over a Roslyn <see cref="Solution"/>. Single home for
/// the "which document / project is this native path?" question so every
/// feature agrees on path identity (<see cref="NativePaths"/>): the host
/// canonicalizes paths, which on Windows yields <c>\\?\</c>-prefixed
/// spellings that must still resolve. [GitHub #110]
/// </summary>
internal static class SolutionPaths
{
    /// <summary>Find a regular (non-generated) document by file path.</summary>
    internal static Document? FindDocument(PathIdentity paths, Solution solution, string filePath)
    {
        return DocumentsAt(paths, solution, filePath).FirstOrDefault();
    }

    /// <summary>
    /// Every regular document at <paramref name="filePath"/>: one per target framework of a
    /// multi-targeted project. [NETFX-PROJECTS-CSHARP]
    /// </summary>
    internal static IEnumerable<Document> DocumentsAt(
        PathIdentity paths,
        Solution solution,
        string filePath
    )
    {
        return solution
            .Projects.SelectMany(project => project.Documents)
            .Where(document => paths.AreEqual(document.FilePath, filePath));
    }

    /// <summary>
    /// Every additional document at <paramref name="filePath"/>: a Razor file is one, once per
    /// target framework of each project that lists it. [RAZOR-ARCHITECTURE-DOCUMENTS]
    /// </summary>
    internal static IEnumerable<TextDocument> AdditionalDocumentsAt(
        PathIdentity paths,
        Solution solution,
        string filePath
    )
    {
        return solution
            .Projects.SelectMany(project => project.AdditionalDocuments)
            .Where(document => paths.AreEqual(document.FilePath, filePath));
    }

    /// <summary>The projects that list any additional document (Razor or generic <c>#line</c>-mapped template).</summary>
    internal static IEnumerable<Project> ProjectsWithAdditionalDocuments(Solution solution)
    {
        return solution.Projects.Where(project => project.AdditionalDocuments.Any());
    }

    /// <summary>Whether any project lists an additional document.</summary>
    internal static bool HasAdditionalDocuments(Solution solution)
    {
        return ProjectsWithAdditionalDocuments(solution).Any();
    }

    /// <summary>Find a loaded project by its project-file path.</summary>
    internal static Project? FindProject(PathIdentity paths, Solution solution, string projectPath)
    {
        return solution.Projects.FirstOrDefault(project =>
            paths.AreEqual(project.FilePath, projectPath)
        );
    }
}
