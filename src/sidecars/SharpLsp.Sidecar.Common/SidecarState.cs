using System.Collections.Immutable;
using Serilog.Events;
using SharpLsp.Sidecar.Common.Logging;
using SharpLsp.Sidecar.Common.Messages;
using SharpLsp.Sidecar.Common.Solutions;

namespace SharpLsp.Sidecar.Common;

/// <summary>
/// The root of everything a sidecar remembers that does not belong to one language. The
/// process entry point makes one and hands it down; two roots share nothing, so two
/// sidecars in one process cannot see each other. Implements [SHARPLSP-ARCHITECTURE-STATE].
/// </summary>
public class SidecarState
{
    /// <summary>Path identity, its resolved links remembered for a moment.</summary>
    public PathIdentity Paths { get; } = new();

    /// <summary>The load step announced last; the host names its target. [PERF-PROGRESSIVE-LOAD]</summary>
    public Signal<LoadProgressEvent?> Progress { get; } = new(null);

    /// <summary>How many times the SDK restored each project.</summary>
    internal Signal<ImmutableDictionary<string, int>> Restores { get; } = ByPath<int>();

    /// <summary>The inherited inputs last proven for each project. [DIAG-RESTORE]</summary>
    internal Signal<ImmutableDictionary<string, ImmutableArray<string>>> ProvenInputs { get; } =
        ByPath<ImmutableArray<string>>();

    /// <summary>
    /// Projects whose restore failed (and their transitive dependents), mapped to the failure
    /// reason, when the rest of the workspace still loaded. [DIAG-RESTORE]
    /// </summary>
    public Signal<IReadOnlyDictionary<string, string>?> RestoreFailures { get; } = new(null);

    /// <summary>
    /// The workspace's projects in this language that the other one references: their callers
    /// there are invisible here, so their public symbols are never reported unused (#617).
    /// [ANALYZERS-TRUTH]
    /// </summary>
    public Signal<CrossLanguageReferences> CrossLanguage { get; } =
        new(CrossLanguageReferences.None());

    /// <summary>
    /// Whether analyzers report beside the compiler diagnostics, which are never suppressed
    /// by it. [DIAG-CATEGORIES-ANALYZER]
    /// </summary>
    public Signal<bool> AnalyzersEnabled { get; } = new(true);

    /// <summary>Whether the host asked for dead code; each language has its own default.</summary>
    public Signal<bool> DeadCodeEnabled { get; } = new(false);

    /// <summary>Whether the workspace is the entire world.</summary>
    public Signal<bool> Monorepo { get; } = new(false);

    /// <summary>Whether the editor pulls diagnostics again when told to. [DIAG-LSP-REFRESH]</summary>
    public Signal<bool> RefreshSupported { get; } = new(false);

    /// <summary>Only explicit workspace loads may restore stale SDK assets. [DIAG-RESTORE]</summary>
    public Signal<bool> AutoRestoreOnOpen { get; } = new(true);

    /// <summary>Live minimum log level updated by the host's <c>logging/configure</c> RPC (#564). [SIDECAR-OBSERVABILITY]</summary>
    public Signal<LogEventLevel> LogLevel { get; } =
        new(SidecarLog.HostLevel(Environment.GetEnvironmentVariable(SidecarLog.LevelVariable)));

    /// <summary>Most recently opened active editor document, used to prioritize project loading ([PERF-PROGRESSIVE-LOAD]).</summary>
    public Signal<string?> ActiveDocument { get; } = new(null);

    /// <summary>Announce one project's load step; with nobody observing, it goes nowhere.</summary>
    public void Report(string phase, string project, int done, int total)
    {
        Progress.Value = new LoadProgressEvent(phase, project, done, total, "");
    }

    /// <summary>A signal of values keyed by path, however each path is spelled.</summary>
    protected static Signal<ImmutableDictionary<string, T>> ByPath<T>()
    {
        return new(ImmutableDictionary.Create<string, T>(NativePaths.Comparer));
    }
}
