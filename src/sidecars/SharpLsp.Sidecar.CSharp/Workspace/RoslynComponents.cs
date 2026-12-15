using System.Collections.Immutable;
using Microsoft.CodeAnalysis.CodeFixes;
using Microsoft.CodeAnalysis.CodeRefactorings;
using Microsoft.CodeAnalysis.Diagnostics;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// The stateless components the bundled Roslyn ships, read from its assemblies on first use:
/// constants of the build, never state. Implements [SHARPLSP-ARCHITECTURE-STATE].
/// </summary>
internal static class RoslynComponents
{
    /// <summary>Every code fix Roslyn offers.</summary>
    public static ImmutableArray<CodeFixProvider> Fixes { get; } =
        AnalyzerDiagnosticResolver.DiscoverProviders<CodeFixProvider>();

    /// <summary>Every refactoring Roslyn offers, and SharpLsp's own.</summary>
    public static ImmutableArray<CodeRefactoringProvider> Refactorings { get; } =
    [
        .. AnalyzerDiagnosticResolver.DiscoverProviders<CodeRefactoringProvider>(),
        new MergeDeclarationAssignmentCodeRefactoringProvider(),
        new MoveTypeOut.MoveTypeOutCodeRefactoringProvider(),
    ];

    /// <summary>The analyzers whose diagnostics a fix in <see cref="Fixes"/> acts on.</summary>
    public static ImmutableArray<DiagnosticAnalyzer> FixableAnalyzers { get; } =
        AnalyzerDiagnosticResolver.DiscoverFixableAnalyzers(Fixes);

    /// <summary>
    /// The IDE code-style analyzers — the same set the code-action host runs, so diagnostics
    /// and quick fixes always agree. Scoped to analyzers whose rule ids start with <c>IDE</c>:
    /// the feature assemblies also host build/config analyzers (e.g. the file-based-programs
    /// analyzer) whose own defaults must never leak into the editor report
    /// ([DIAG-CATEGORIES-ANALYZER]).
    /// </summary>
    public static ImmutableArray<DiagnosticAnalyzer> IdeStyleAnalyzers { get; } =
    [
        .. AnalyzerDiagnosticResolver
            .DiscoverProviders<DiagnosticAnalyzer>()
            .Where(AnalyzerDiagnosticResolver.SupportsIdeRule),
    ];
}
