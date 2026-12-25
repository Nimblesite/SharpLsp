using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Completion;
using SharpLsp.Sidecar.CSharp.Razor;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>Completions the editor was given, which a resolve answers from.</summary>
/// <param name="List">Roslyn's list, in the order the editor was given it.</param>
/// <param name="Document">The snapshot it was listed for.</param>
/// <param name="Origin">The Razor file it was asked in, if any.</param>
internal sealed record OfferedCompletions(
    CompletionList List,
    Document Document,
    RazorProjection? Origin
);
