using System.Collections.Immutable;
using Microsoft.CodeAnalysis.CodeFixes;
using Microsoft.CodeAnalysis.CodeRefactorings;
using Microsoft.CodeAnalysis.Diagnostics;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// The components the bundled Roslyn ships, read from its assemblies on first use and held by
/// the sidecar's root. Implements [SHARPLSP-ARCHITECTURE-STATE].
/// </summary>
internal sealed class RoslynComponents
{
    private readonly Lazy<ImmutableArray<CodeFixProvider>> _fixes = new(
        AnalyzerDiagnosticResolver.DiscoverProviders<CodeFixProvider>
    );

    private readonly Lazy<ImmutableArray<CodeRefactoringProvider>> _refactorings = new(() =>
        [
            .. AnalyzerDiagnosticResolver.DiscoverProviders<CodeRefactoringProvider>(),
            new MergeDeclarationAssignmentCodeRefactoringProvider(),
            new MoveTypeOut.MoveTypeOutCodeRefactoringProvider(),
        ]
    );

    private readonly Lazy<ImmutableArray<DiagnosticAnalyzer>> _fixableAnalyzers;

    private readonly Lazy<ImmutableArray<DiagnosticAnalyzer>> _ideStyleAnalyzers = new(() =>
        [
            .. AnalyzerDiagnosticResolver
                .DiscoverProviders<DiagnosticAnalyzer>()
                .Where(AnalyzerDiagnosticResolver.SupportsIdeRule),
        ]
    );

    public RoslynComponents()
    {
        _fixableAnalyzers = new(() => AnalyzerDiagnosticResolver.DiscoverFixableAnalyzers(Fixes));
    }

    /// <summary>Every code fix Roslyn offers.</summary>
    public ImmutableArray<CodeFixProvider> Fixes => _fixes.Value;

    /// <summary>Every refactoring Roslyn offers, and SharpLsp's own.</summary>
    public ImmutableArray<CodeRefactoringProvider> Refactorings => _refactorings.Value;

    /// <summary>The analyzers whose diagnostics a fix in <see cref="Fixes"/> acts on.</summary>
    public ImmutableArray<DiagnosticAnalyzer> FixableAnalyzers => _fixableAnalyzers.Value;

    /// <summary>
    /// The IDE code-style analyzers — the same set the code-action host runs, so diagnostics
    /// and quick fixes always agree. Scoped to analyzers whose rule ids start with <c>IDE</c>:
    /// the feature assemblies also host build/config analyzers (e.g. the file-based-programs
    /// analyzer) whose own defaults must never leak into the editor report
    /// ([DIAG-CATEGORIES-ANALYZER]).
    /// </summary>
    public ImmutableArray<DiagnosticAnalyzer> IdeStyleAnalyzers => _ideStyleAnalyzers.Value;
}
