using System.Collections.Immutable;
using System.Runtime.CompilerServices;
using Microsoft.AspNetCore.Razor.Language;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Diagnostics;
using Microsoft.CodeAnalysis.MSBuild;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Debugging;
using SharpLsp.Sidecar.CSharp.Workspace;
using SharpLsp.Sidecar.CSharp.Workspace.ImportFixes;

namespace SharpLsp.Sidecar.CSharp;

/// <summary>
/// The root of everything the C# sidecar remembers. Each field is a signal of an immutable
/// value, or a table of facts derived from a Roslyn object that lives exactly as long as that
/// object. Implements [SHARPLSP-ARCHITECTURE-STATE].
/// </summary>
internal sealed class CSharpState : SidecarState
{
    // ── The loaded workspace ────────────────────────────────────────

    public Signal<MSBuildWorkspace?> Workspace { get; } = new(null);
    public Signal<WorkspaceEventRegistration?> WorkspaceFailures { get; } = new(null);

    /// <summary>The only authority on what is loaded; changed under the solution lock.</summary>
    public Signal<Solution?> Solution { get; } = new(null);

    public Signal<IReadOnlyDictionary<string, string>?> RestoreFailures { get; } = new(null);

    /// <summary>
    /// Distinct workspace-load failure summaries already logged: MSBuild reports the same
    /// type-load failure once per project (issue #78).
    /// </summary>
    public Signal<ImmutableHashSet<string>> LoggedFailures { get; } =
        new(ImmutableHashSet.Create<string>(StringComparer.Ordinal));

    /// <summary>
    /// Text edits that arrived before the workspace finished loading, replayed after it so
    /// live edits sent during warm-up are not lost.
    /// </summary>
    public Signal<ImmutableDictionary<string, string>> PendingTextEdits { get; } = ByPath<string>();

    /// <summary>The load adopting each owning project. [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING]</summary>
    public Signal<ImmutableDictionary<string, Lazy<Task>>> OwningLoads { get; } =
        ByPath<Lazy<Task>>();

    /// <summary>Project file path → the framework the user made active. [NETFX-CONTEXT]</summary>
    public Signal<ImmutableDictionary<string, string>> ActiveFrameworks { get; } = ByPath<string>();

    public Signal<bool> IsDisposed { get; } = new(false);

    // ── File-based apps and scripts ─────────────────────────────────

    /// <summary>No project is loaded: each loose document that arrives loads as its own app.</summary>
    public Signal<bool> IsProjectless { get; } = new(false);

    /// <summary>
    /// The project-less workspace is a folder, so a source a project owns opens that
    /// project in its place (#470). One opened on a file keeps its apps (#673).
    /// </summary>
    public Signal<bool> IsProjectlessDirectory { get; } = new(false);

    public Signal<AdhocWorkspace?> AdhocWorkspace { get; } = new(null);

    public Signal<ImmutableDictionary<string, IReadOnlyList<PackageRef>>> Packages { get; } =
        ByPath<IReadOnlyList<PackageRef>>();

    public Signal<ImmutableDictionary<string, IReadOnlyList<FileDirective>>> Directives { get; } =
        ByPath<IReadOnlyList<FileDirective>>();

    public Signal<ImmutableDictionary<string, ProjectlessDegradation>> Degradations { get; } =
        ByPath<ProjectlessDegradation>();

    /// <summary>The newest package resolution of each root; an older one changes nothing.</summary>
    public Signal<ImmutableDictionary<string, long>> PackageGenerations { get; } = ByPath<long>();

    public Signal<long> LastPackageGeneration { get; } = new(0);

    /// <summary>File-based package restores begun since this workspace was created.</summary>
    public Signal<long> PackageRestores { get; } = new(0);

    public Signal<CancellationTokenSource> PackageCancellation { get; } =
        new(new CancellationTokenSource());

    /// <summary>Active restore tasks and the root generation each one updates.</summary>
    public Signal<ImmutableDictionary<Task, PackageResolution>> PackageResolutions { get; } =
        new([]);

    /// <summary>One metadata reference per assembly file. [SIDECAR-PROCESS-MEMORY]</summary>
    public Signal<ImmutableDictionary<string, SharedReference>> MetadataReferences { get; } =
        ByPath<SharedReference>();

    // ── What the host configured ────────────────────────────────────

    /// <summary>
    /// How long a file-based app's directive edit waits before its packages are restored, so a
    /// directive typed keystroke by keystroke restores once (<c>server.debounce_ms</c>).
    /// Implements [SCRIPT-RELOAD].
    /// </summary>
    public Signal<TimeSpan> DirectiveReloadDebounce { get; } = new(TimeSpan.Zero);

    /// <summary>The fixes, refactorings and analyzers of the bundled Roslyn.</summary>
    public RoslynComponents Components { get; } = new();

    // ── What the editor was last offered ────────────────────────────

    public Signal<OfferedLists<OfferedCompletions>> Completions { get; } = new(new(0, []));

    /// <summary>The code actions still resolvable.</summary>
    public Signal<OfferedActions> Actions { get; } = new(new OfferedActions(0, []));

    /// <summary>
    /// The fix-all behind every fix key seen while listing fixes. Keyed by the
    /// provider-qualified fix key: two providers may share an equivalence key.
    /// </summary>
    public Signal<ImmutableDictionary<string, FixAllCapability>> FixAll { get; } = new([]);

    /// <summary>The Razor actions offered last, under ids that count down. [RAZOR-CODE-ACTIONS]</summary>
    public Signal<ImmutableDictionary<int, WorkspaceEditResult>> RazorActions { get; } = new([]);

    public Signal<int> LastRazorAction { get; } = new(0);

    // ── Debugging ───────────────────────────────────────────────────

    /// <summary>The live hot reload sessions, oldest first. [DEBUG-FEATURES-HOT-RELOAD]</summary>
    public Signal<ImmutableList<HotReloadSession>> HotReloadSessions { get; } = new([]);

    // ── Razor ───────────────────────────────────────────────────────

    /// <summary>Projects whose markup engine failure is already logged. [RAZOR-ERRORS]</summary>
    public Signal<ImmutableHashSet<string>> LoggedRazorProjects { get; } =
        new(ImmutableHashSet.Create<string>(StringComparer.Ordinal));

    // ── Facts derived from a Roslyn object, dropped with it ─────────

    /// <summary>The tag helpers of each compilation. [RAZOR-ARCHITECTURE-ENGINE]</summary>
    public ConditionalWeakTable<Compilation, TagHelperCollection> TagHelpers { get; } = [];

    /// <summary>
    /// Completed analyzer diagnostics of each document snapshot: caret moves reuse them.
    /// [DIAG-ANALYSIS-CANCELLATION]
    /// </summary>
    public ConditionalWeakTable<Document, ReportedDiagnostics> AnalyzerReports { get; } = [];

    /// <summary>The load failures of each analyzer reference. [DIAG-CATEGORIES-ANALYZER]</summary>
    public ConditionalWeakTable<AnalyzerFileReference, AnalyzerFailureLog> AnalyzerLoads { get; } =
    [];

    /// <summary>The static classes each referenced assembly declares. [REFACTOR-IMPORT-CSHARP]</summary>
    public ConditionalWeakTable<IAssemblySymbol, StaticClasses> StaticClasses { get; } = [];
}
