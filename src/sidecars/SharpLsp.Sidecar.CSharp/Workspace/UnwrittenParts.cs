using Microsoft.CodeAnalysis;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// What the compiler cannot know about a project whose source generator needs a newer
/// compiler than the one running: whether a partial member has its implementation
/// part. Generators write those parts (<c>[LibraryImport]</c>, <c>[GeneratedRegex]</c>,
/// <c>[LoggerMessage]</c>), so without the generator every such member is called an
/// error while the command-line build, whose compiler loads it, is clean (#636). Those
/// errors are withheld for that project alone, its load-failure warning says so, and
/// every other finding stays. A generator that fails to load for a reason the build
/// shares excuses nothing ([DIAG-CATEGORIES-ANALYZER], [DIAG-TRUTH-GUARANTEES]).
/// </summary>
internal static class UnwrittenParts
{
    /// <summary>A partial method with accessibility modifiers has no implementation part.</summary>
    private const string Method = "CS8795";

    /// <summary>A partial property has no implementation part.</summary>
    private const string Property = "CS9248";

    /// <summary>A partial constructor or event has no implementation part.</summary>
    private const string Member = "CS9275";

    /// <summary>The compiler's findings about <paramref name="project"/> that it can know.</summary>
    public static IEnumerable<Diagnostic> Known(
        CSharpState state,
        Project project,
        IEnumerable<Diagnostic> found
    )
    {
        return AnalyzerLoadMonitor.LostGenerators(state, project)
            ? found.Where(diagnostic => diagnostic.Id is not (Method or Property or Member))
            : found;
    }
}
