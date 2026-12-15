using System.Collections.Immutable;
using Microsoft.CodeAnalysis;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>The completed analyzer diagnostics of one document snapshot.</summary>
internal sealed record ReportedDiagnostics(ImmutableArray<Diagnostic> Items);
