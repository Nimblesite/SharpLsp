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
    internal static Document? FindDocument(Solution solution, string filePath)
    {
        return DocumentsAt(solution, filePath).FirstOrDefault();
    }

    /// <summary>
    /// Every regular document at <paramref name="filePath"/>: one per target framework of a
    /// multi-targeted project. [NETFX-PROJECTS-CSHARP]
    /// </summary>
    internal static IEnumerable<Document> DocumentsAt(Solution solution, string filePath)
    {
        return solution
            .Projects.SelectMany(project => project.Documents)
            .Where(document => NativePaths.AreEqual(document.FilePath, filePath));
    }

    /// <summary>
    /// Every additional document at <paramref name="filePath"/>: a Razor file is one, once per
    /// target framework of each project that lists it. [RAZOR-ARCHITECTURE-DOCUMENTS]
    /// </summary>
    internal static IEnumerable<TextDocument> AdditionalDocumentsAt(
        Solution solution,
        string filePath
    )
    {
        return solution
            .Projects.SelectMany(project => project.AdditionalDocuments)
            .Where(document => NativePaths.AreEqual(document.FilePath, filePath));
    }

    /// <summary>The projects that list a Razor file. [RAZOR-ARCHITECTURE-DOCUMENTS]</summary>
    internal static IEnumerable<Project> RazorProjects(Solution solution)
    {
        return solution.Projects.Where(project =>
            project.AdditionalDocuments.Any(document => NativePaths.IsRazor(document.FilePath))
        );
    }

    /// <summary>Whether any project lists a Razor file. [RAZOR-ARCHITECTURE-DOCUMENTS]</summary>
    internal static bool HasRazorDocuments(Solution solution)
    {
        return RazorProjects(solution).Any();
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
    internal static Project? FindProject(Solution solution, string projectPath)
    {
        return solution.Projects.FirstOrDefault(project =>
            NativePaths.AreEqual(project.FilePath, projectPath)
        );
    }
}
