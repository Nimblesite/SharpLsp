using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Diagnostics;
using Microsoft.CodeAnalysis.Text;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// One analyzer reference Roslyn refused to load — the failure the SDK build
/// reports as <c>CS9057</c>/<c>CS8032</c> and the sidecar must never drop
/// silently ([DIAG-CATEGORIES-ANALYZER]).
/// </summary>
internal sealed record AnalyzerLoadFailure(
    string AnalyzerPath,
    string Code,
    string Kind,
    string Message,
    Version? ReferencedCompilerVersion
)
{
    /// <summary>
    /// The failure as a project-level warning at the project URI, zero-length
    /// range at line zero — where the project's other ownerless findings live.
    /// </summary>
    public DiagnosticResult ToDiagnostic(string projectPath)
    {
        return DocumentPosition.ToDiagnostic(
            new FileLinePositionSpan(projectPath, new LinePosition(0, 0), new LinePosition(0, 0)),
            Code,
            "Warning", // The SDK build reports CS9057/CS8032 as warnings.
            Message
        );
    }
}

/// <summary>
/// Observes <see cref="AnalyzerFileReference.AnalyzerLoadFailed"/> for every
/// analyzer reference the sidecar loads, so a reference Roslyn refuses to load —
/// usually one built against a newer Roslyn than the sidecar hosts — is logged
/// as a structured warning and reported at its project instead of vanishing
/// ([DIAG-CATEGORIES-ANALYZER]). Roslyn raises the event only on the first
/// <see cref="AnalyzerFileReference.GetAnalyzers"/> call per reference, so every
/// load flows through <see cref="GetAnalyzers"/> and each failure record lives
/// exactly as long as its reference.
/// </summary>
internal static class AnalyzerLoadMonitor
{
    /// <summary>The SDK build's code for an analyzer referencing a newer compiler.</summary>
    public const string NewerCompilerCode = "CS9057";

    /// <summary>The SDK build's code for an analyzer that cannot be created or loaded.</summary>
    public const string UnloadableAnalyzerCode = "CS8032";

    /// <summary>
    /// The analyzers of one reference, with every load failure recorded — the
    /// single loading door for project analyzer references.
    /// </summary>
    public static ImmutableArray<DiagnosticAnalyzer> GetAnalyzers(
        CSharpState state,
        AnalyzerReference reference,
        string language
    )
    {
        if (reference is not AnalyzerFileReference file)
        {
            return reference.GetAnalyzers(language);
        }
        // The log subscribes to AnalyzerLoadFailed before the first load, whose
        // failure Roslyn raises once and never again.
        _ = state.AnalyzerLoads.GetValue(file, Attach);
        return AnalyzerFailureLog.Load(file, language);
    }

    /// <summary>
    /// Every load failure among the project's analyzer references. Each
    /// reference's load is forced, so a project pull can never miss one: a
    /// project whose analyzers failed to load never answers clean and empty.
    /// </summary>
    public static ImmutableArray<AnalyzerLoadFailure> ProjectFailures(
        CSharpState state,
        Project project
    )
    {
        return
        [
            .. project
                .AnalyzerReferences.OfType<AnalyzerFileReference>()
                .SelectMany(file => state.AnalyzerLoads.GetValue(file, Attach).Force(file)),
        ];
    }

    private static AnalyzerFailureLog Attach(AnalyzerFileReference reference)
    {
        return new AnalyzerFailureLog(reference);
    }
}
