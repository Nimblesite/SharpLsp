// Navigation methods implement [DEFINITION-CSHARP].
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.MSBuild;
using Microsoft.CodeAnalysis.Text;
using Outcome;
using Serilog;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.Common.Logging;
using SharpLsp.Sidecar.Common.Solutions;
using CodeActionsResult = Outcome.Result<
    System.Collections.Generic.List<SharpLsp.Sidecar.CSharp.CodeActionItem>,
    string
>;
using CompletionsResult = Outcome.Result<
    System.Collections.Generic.List<SharpLsp.Sidecar.CSharp.CompletionItem>,
    string
>;
using ResolveResult = Outcome.Result<SharpLsp.Sidecar.CSharp.WorkspaceEditResult, string>;
using VoidResult = Outcome.Result<Outcome.Unit, string>;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Manages the Roslyn MSBuildWorkspace lifecycle.
/// Provides semantic operations: diagnostics, completions, hover, go-to-definition.
/// </summary>
internal sealed partial class WorkspaceManager : IDisposable
{
    private readonly Func<CancellationToken, Task<VoidResult>>? _diagnosticsChanged;

    /// <summary>The host invalidates its diagnostic query after a background compiler mutation.</summary>
    public WorkspaceManager(Func<CancellationToken, Task<VoidResult>>? diagnosticsChanged = null)
    {
        _diagnosticsChanged = diagnosticsChanged;
    }

    private MSBuildWorkspace? _workspace;
    private WorkspaceEventRegistration? _workspaceFailedRegistration;
    private Solution? _solution;
    private IReadOnlyDictionary<string, string>? _restoreFailures;

    /// <summary>No project is loaded: each loose document that arrives loads as its own app.</summary>
    private bool _isProjectless;

    /// <summary>The project-less workspace is a folder, so a source a project owns opens that
    /// project in its place (#470). One opened on a file keeps its apps (#673).</summary>
    private bool _isProjectlessDirectory;
    private int _disposeState;
    private readonly CodeActionResolver _codeActionResolver = new();

    // Roslyn's Solution is immutable; mutating _solution = _solution.WithX(...)
    // is a non-atomic read-modify-write. Concurrent didChange and workspace-load
    // mutations would drop edits, leaving Roslyn with stale text.
    private readonly SemaphoreSlim _solutionMutationLock = new(1, 1);
    private readonly SemaphoreSlim _projectlessLoadLock = new(1, 1);

    // Distinct workspace-load failure summaries already logged. MSBuild reports
    // the same type-load failure once per project, so de-duplicating prevents the
    // log flood described in issue #78.
    private readonly HashSet<string> _loggedWorkspaceFailures = new(StringComparer.Ordinal);

    /// <summary>Whether <see cref="Dispose" /> ran: the MSBuild workspace, and its BuildHost, are released.</summary>
    internal bool IsDisposed => Volatile.Read(ref _disposeState) != 0;

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposeState, 1) != 0)
        {
            return;
        }

        _packageResolutionGenerations.Clear();
        _packageResolutionCancellation.Cancel();
        DrainPackageResolutions();
        _packageResolutionCancellation.Dispose();
        _codeActionResolver.ClearPendingActions();
        _razorActions = [];
        _workspaceFailedRegistration?.Dispose();
        _workspace?.Dispose();
        _adhocWorkspace?.Dispose();
        _solutionMutationLock.Dispose();
        _projectlessLoadLock.Dispose();
    }

    // Pending text edits keyed by file path that arrived BEFORE the workspace
    // finished loading. We replay them after OpenAsync completes so live edits
    // sent during workspace warmup aren't silently lost.
    private readonly Dictionary<string, string> _pendingTextEdits = new(NativePaths.Comparer);

    private readonly Dictionary<string, IReadOnlyList<PackageRef>> _documentPackages = new(
        NativePaths.Comparer
    );
    private readonly Dictionary<string, IReadOnlyList<FileDirective>> _documentDirectives = new(
        NativePaths.Comparer
    );
    private readonly System.Collections.Concurrent.ConcurrentDictionary<
        string,
        ProjectlessDegradation
    > _projectlessDegradations = new(NativePaths.Comparer);
    private readonly System.Collections.Concurrent.ConcurrentDictionary<
        string,
        long
    > _packageResolutionGenerations = new(NativePaths.Comparer);
    private CancellationTokenSource _packageResolutionCancellation = new();
    private long _nextPackageResolutionGeneration;

    public bool IsLoaded => _solution is not null;

    /// <summary>Current workspace state, including visible file-based fallback mode.</summary>
    public string Status =>
        !_projectlessDegradations.IsEmpty ? "filebased-degraded"
        : IsLoaded ? "loaded"
        : "not_loaded";

    /// <summary>Open a solution or project file via MSBuildWorkspace.</summary>
    public async Task<VoidResult> OpenAsync(string path, CancellationToken ct = default)
    {
        try
        {
            // Extended-length (`\\?\`) spellings — produced by callers that
            // canonicalize, e.g. Rust's std::fs::canonicalize — break
            // MSBuild's solution loading and relative-path resolution.
            // Normalize at the boundary so every downstream consumer sees the
            // normal form. [GitHub #110]
            var normalized = NativePaths.NormalizeFullPath(path);
            return await OpenCoreAsync(normalized, ct).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            return VoidResult.Failure(ex.Message);
        }
    }

    /// <summary>Update the in-memory text for a document (live editing).</summary>
    public async Task<VoidResult> UpdateDocumentTextAsync(
        string filePath,
        string newText,
        CancellationToken ct = default
    )
    {
        try
        {
            if (_isProjectless && !IsProjectedDocument(filePath))
            {
                await _projectlessLoadLock.WaitAsync(ct).ConfigureAwait(false);
                try
                {
                    var document = await FindDocumentAsync(filePath, ct).ConfigureAwait(false);
                    if (document is null)
                    {
                        var initResult = await OpenOwnerInsteadAsync(filePath, newText, ct)
                            .ConfigureAwait(false)
                            ?? await OpenProjectlessAsync(filePath, ct).ConfigureAwait(false);
                        if (initResult.IsError)
                        {
                            return initResult;
                        }
                    }
                }
                finally
                {
                    _ = _projectlessLoadLock.Release();
                }
            }

            await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                if (_solution is null)
                {
                    // Workspace still loading. Stash the edit; OpenAsync will
                    // replay it once the solution is materialized.
                    _pendingTextEdits[filePath] = newText;
                    return new VoidResult.Ok<Unit, string>(Unit.Value);
                }

                if (IsProjectedDocument(filePath))
                {
                    UpdateRazorText(filePath, newText);
                    return new VoidResult.Ok<Unit, string>(Unit.Value);
                }

                var document = await FindDocumentAsync(filePath, ct).ConfigureAwait(false);
                if (document is null)
                {
                    return AdoptOwner(filePath, newText);
                }

                _solution = TargetFrameworks.WithTextInEveryContext(
                    _solution,
                    document,
                    SourceText.From(newText)
                );

                // Auto-update the closure and packages if they changed during a live edit
                if (document.Project.Solution.Workspace is AdhocWorkspace)
                {
                    var updateResult = await UpdateProjectlessClosureAsync(document, newText, ct)
                        .ConfigureAwait(false);
                    if (updateResult.IsError)
                    {
                        return updateResult;
                    }
                }

                return new VoidResult.Ok<Unit, string>(Unit.Value);
            }
            finally
            {
                _ = _solutionMutationLock.Release();
            }
        }
        catch (Exception ex)
        {
            return VoidResult.Failure(ex.Message);
        }
    }

    /// <summary>Get completion items at a position.</summary>
    public async Task<CompletionsResult> GetCompletionsAsync(
        string filePath,
        int line,
        int character,
        CancellationToken ct = default
    )
    {
        try
        {
            var items = await GetCompletionsCoreAsync(filePath, line, character, ct)
                .ConfigureAwait(false);
            // A Razor file's markup adds its own items. [RAZOR-FEATURES-COMPLETION]
            if (NativePaths.IsRazor(filePath))
            {
                var markup = await MarkupCompletionsAsync(
                        filePath,
                        (line, character),
                        items.Count > 0,
                        ct
                    )
                    .ConfigureAwait(false);
                items = [.. markup, .. items];
            }

            return new CompletionsResult.Ok<List<CompletionItem>, string>(items);
        }
        catch (Exception ex)
        {
            return CompletionsResult.Failure(ex.Message);
        }
    }

    /// <summary>Get available code actions (fixes + refactorings) for a range.</summary>
    public Task<CodeActionsResult> GetCodeActionsAsync(
        string filePath,
        int startLine,
        int startCharacter,
        int endLine,
        int endCharacter,
        CancellationToken ct = default
    )
    {
        if (IsRazorRequest(filePath))
        {
            var range = new LinePositionSpan(
                new LinePosition(startLine, startCharacter),
                new LinePosition(endLine, endCharacter)
            );
            return GetRazorCodeActionsAsync(filePath, range, ct);
        }

        return RunDocumentQueryAsync(
            filePath,
            [],
            async document =>
            {
                var text = await document.GetTextAsync(ct).ConfigureAwait(false);
                var startPos = text.Lines.GetPosition(new LinePosition(startLine, startCharacter));
                var endPos = text.Lines.GetPosition(new LinePosition(endLine, endCharacter));
                var span = TextSpan.FromBounds(startPos, Math.Max(startPos, endPos));
                return await _codeActionResolver
                    .GetCodeActionsAsync(document, span, ct)
                    .ConfigureAwait(false);
            },
            ct
        );
    }

    /// <summary>Resolve a code action by ID to a workspace edit.</summary>
    public async Task<ResolveResult> ResolveCodeActionAsync(
        int actionId,
        CancellationToken ct = default
    )
    {
        try
        {
            return _solution is not { } solution ? ResolveResult.Failure("No solution loaded")
                : IsRazorAction(actionId) ? ResolveRazorCodeAction(actionId)
                : await _codeActionResolver
                    .ResolveAsync(actionId, solution, ct)
                    .ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            return ResolveResult.Failure(ex.Message);
        }
    }

    private ResolveResult ResolveRazorCodeAction(int actionId)
    {
        var result = ResolveRazorAction(actionId);
        return result is null
            // [REFACTOR-NEVER-SILENT]: the same plain-words reason as every other
            // unknown or expired action id.
            ? ResolveResult.Failure(CodeActionResolver.StaleActionReason)
            : new ResolveResult.Ok<WorkspaceEditResult, string>(result);
    }

    // Names every candidate so the user can copy one straight into sharplsp.toml, and names
    // the setting so the message is actionable rather than merely descriptive.
    // Implements [SCRIPT-DEGRADE] and [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
    private static string AmbiguousSolutionMessage(string path, string[] candidates)
    {
        var names = string.Join(", ", candidates.Select(NativePaths.NameOf));
        return $"Found {candidates.Length} solutions under '{path}' ({names}), so which one to "
            + "load is ambiguous. Set `csharp.solution_path` in sharplsp.toml to the solution "
            + "you want, relative to the workspace root.";
    }

    private async Task<VoidResult> OpenCoreAsync(string path, CancellationToken ct)
    {
        _loggedWorkspaceFailures.Clear();

        var discovered = SolutionLoader.Discover(path);
        if (discovered.IsError)
        {
            return VoidResult.Failure(!discovered ?? "Search failed");
        }

        var (target, candidates) = +discovered;
        var standalone = (+discovered).Projects;
        await RecordCrossLanguageReferencesAsync(path, ct).ConfigureAwait(false);

        if (target is null)
        {
            if (Directory.Exists(path))
            {
                // Ambiguity is not absence. Discovery also returns "no target" when the root
                // holds SEVERAL solutions and it refused to guess; deferring there would
                // analyse a real repository as loose files, resolving no project reference
                // and reporting phantom diagnostics across the whole tree. Surface the
                // choice instead. Implements [SCRIPT-DEGRADE].
                if (candidates.Length > 0)
                {
                    return VoidResult.Failure(AmbiguousSolutionMessage(path, candidates));
                }

                // The host eagerly opened a workspace folder, but it contains no projects.
                // We cannot load a directory as a file-based app. Instead, we succeed
                // initialization but defer actual workspace creation until a file is opened.
                _isProjectless = true;
                _isProjectlessDirectory = true;
                return new VoidResult.Ok<Unit, string>(Unit.Value);
            }

            // No solution or project owns this path: load it as a file-based app or script.
            // Every later loose document loads as its own app too, as in a project-less
            // folder, or the second app opened without a folder is never loaded (#673). The
            // picked app is the workspace now, so a project's source no longer opens in its
            // place. A failed open changes nothing: a project-less folder keeps loading its apps.
            // Implements [SCRIPT-DETECT] and [SCRIPT-MULTIROOT].
            var opened = await OpenProjectlessAsync(path, ct).ConfigureAwait(false);
            _isProjectless |= !opened.IsError;
            _isProjectlessDirectory &= opened.IsError;
            return opened;
        }

        await ResetProjectlessStateAsync(ct).ConfigureAwait(false);

        IReadOnlyDictionary<string, string>? failures = null;
        if (AutoRestoreOnOpen && SolutionFileReader.IsSolutionFile(target))
        {
            var restored = await WorkspaceRestore
                .RestoreSolutionAsync(target, standalone, ct)
                .ConfigureAwait(false);
            if (restored.IsError)
            {
                return VoidResult.Failure(!restored ?? "Could not restore the solution.");
            }
            failures = +restored;
        }
        else if (AutoRestoreOnOpen)
        {
            var restored = await RestoreOwnedAsync(target, standalone, ct).ConfigureAwait(false);
            if (restored.IsError)
            {
                return restored;
            }
        }

        var properties = new Dictionary<string, string>
        {
            ["DesignTimeBuild"] = "true",
            ["BuildingInsideVisualStudio"] = "true",
            ["SkipCompilerExecution"] = "true",
        };

        var nextWorkspace = MSBuildWorkspace.Create(properties);
        var nextFailedRegistration = nextWorkspace.RegisterWorkspaceFailedHandler(
            LogWorkspaceFailure
        );

        // A solution discovery picked does not own the tree: the projects of the same walk
        // it does not list load beside it (#575). [SHARPLSP-ARCHITECTURE-PROJECTS-DISCOVERY]
        Solution loaded;
        try
        {
            loaded = await RoslynProjectLoading
                .LoadDiscoveredAsync(nextWorkspace, target, standalone, failures, ct)
                .ConfigureAwait(false);
        }
        catch
        {
            nextFailedRegistration.Dispose();
            nextWorkspace.Dispose();
            throw;
        }

        // Release the replaced MSBuildWorkspace (and its BuildHost + cached Solution)
        // and any pending code-action closures pinned to it. [SIDECAR-PROCESS-MEMORY]
        MSBuildWorkspace? previousWorkspace;
        WorkspaceEventRegistration? previousFailedRegistration;
        await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            previousWorkspace = _workspace;
            previousFailedRegistration = _workspaceFailedRegistration;
            _workspace = nextWorkspace;
            _workspaceFailedRegistration = nextFailedRegistration;
            _restoreFailures = failures;
            _solution = AddCrossLanguageMetadataReferences(loaded);
            _codeActionResolver.ClearPendingActions();
            _razorActions = [];
            ReplayPendingTextEdits();
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }

        previousFailedRegistration?.Dispose();
        previousWorkspace?.Dispose();

        Log.Information(
            "Loaded {ProjectCount} project(s) from {Target}",
            _solution.ProjectIds.Count,
            target
        );

        return new VoidResult.Ok<Unit, string>(Unit.Value);
    }

    /// <summary>
    /// Restore what the open owns: a solution's own projects, or — with no solution —
    /// every project the walk met. Projects beside a solution are loaded as they stand,
    /// never restored on open: the tree may hold projects mid-build or mid-delete, and
    /// restoring one of those stalled the whole open for the restore timeout. [DIAG-RESTORE]
    /// </summary>
    private static async Task<VoidResult> RestoreOwnedAsync(
        string target,
        string[] standalone,
        CancellationToken ct
    )
    {
        return standalone.Length is 0
            ? await WorkspaceRestore.EnsureTargetAsync(target, ct).ConfigureAwait(false)
            : await WorkspaceRestore.EnsureProjectsAsync(standalone, ct).ConfigureAwait(false);
    }

    /// <summary>
    /// Logs an MSBuildWorkspace load failure to the rolling file at debug level.
    /// The raw diagnostic can carry dozens of identical type-load lines and is
    /// reported once per project; we collapse repeats and skip already-seen
    /// summaries so it no longer floods the editor's Output panel (issue #78).
    /// </summary>
    private void LogWorkspaceFailure(WorkspaceDiagnosticEventArgs args)
    {
        var summary = SidecarLog.CollapseRepeatedLines(args.Diagnostic.Message);
        if (_loggedWorkspaceFailures.Add(summary))
        {
            Log.Debug("Workspace load diagnostic: {Diagnostic}", summary);
        }
    }

    /// <summary>
    /// Replay any didChange edits that arrived before the workspace finished
    /// loading. Caller must hold <see cref="_solutionMutationLock" />.
    /// </summary>
    private void ReplayPendingTextEdits()
    {
        if (_pendingTextEdits.Count == 0 || _solution is null)
        {
            return;
        }

        foreach (var (filePath, newText) in _pendingTextEdits)
        {
            if (IsProjectedDocument(filePath))
            {
                UpdateRazorText(filePath, newText);
                continue;
            }

            var document = SolutionPaths.FindDocument(_solution, filePath);
            if (document is not null)
            {
                _solution = TargetFrameworks.WithTextInEveryContext(
                    _solution,
                    document,
                    SourceText.From(newText)
                );
            }
        }
        _pendingTextEdits.Clear();
    }

    /// <summary>
    /// Replace every cross-language <c>&lt;ProjectReference&gt;</c> with a
    /// metadata reference to the referenced project's built output assembly.
    /// </summary>
    /// <remarks>
    /// Roslyn's <c>MSBuildWorkspace</c> has no F# language service, so it loads a
    /// referenced <c>.fsproj</c> as an <em>empty</em> C# project. That empty
    /// project still carries the F# assembly's name, so it is linked
    /// project-to-project AND its (type-less) compilation shadows the real
    /// built DLL — go-to-definition into F# finds nothing. The fix, per
    /// cross-language reference: drop the empty project-to-project reference,
    /// attach the built DLL as a metadata reference, and remove the orphaned
    /// empty stub project so its assembly identity can no longer shadow the DLL.
    /// The referenced symbol then resolves and <see cref="MetadataNavigator"/>
    /// decompiles it to a navigable location. Same-language (.csproj) references
    /// are already linked correctly and are left untouched. A multi-targeted
    /// <c>.fsproj</c> loads as one stub PER FRAMEWORK, all at the same path, so the
    /// stubs are grouped by path: keyed one-to-one, the second one threw and the
    /// whole workspace failed to open. Implements [DEFINITION-CROSSLANG].
    /// </remarks>
    private static Solution AddCrossLanguageMetadataReferences(Solution solution)
    {
        var fsharpStubs = solution
            .Projects.Where(project =>
                project.FilePath is not null
                && NativePaths.HasExtension(project.FilePath, ".fsproj")
            )
            .ToLookup(project => NormalizedPath(project.FilePath!), project => project.Id);

        foreach (var projectId in solution.ProjectIds.ToList())
        {
            var project = solution.GetProject(projectId);
            if (project?.FilePath is null || !NativePaths.HasExtension(project.FilePath, ".csproj"))
            {
                continue;
            }

            foreach (var referenced in ProjectReferences.ReadReferencedProjects(project.FilePath))
            {
                if (!NativePaths.HasExtension(referenced, ".fsproj"))
                {
                    continue;
                }

                solution = ReplaceCrossLanguageReference(
                    solution,
                    projectId,
                    referenced,
                    fsharpStubs
                );
                project = solution.GetProject(projectId)!;
            }
        }

        // Drop the now-unreferenced empty F# stub projects.
        foreach (var stubId in fsharpStubs.SelectMany(stubs => stubs))
        {
            if (solution.GetProject(stubId) is not null)
            {
                solution = solution.RemoveProject(stubId);
            }
        }

        return solution;
    }

    /// <summary>
    /// Swap a single C# project's reference to an F# project for a metadata
    /// reference to that project's built DLL.
    /// </summary>
    private static Solution ReplaceCrossLanguageReference(
        Solution solution,
        ProjectId projectId,
        string referencedFsproj,
        ILookup<string, ProjectId> fsharpStubs
    )
    {
        var dll = ProjectReferences.FindOutputAssembly(referencedFsproj);
        if (dll is null)
        {
            return solution;
        }

        var project = solution.GetProject(projectId)!;

        // Remove the empty project-to-project reference to the F# stub, whichever
        // framework's stub this project was linked to.
        var stubIds = fsharpStubs[NormalizedPath(referencedFsproj)].ToHashSet();
        foreach (
            var stubRef in project
                .ProjectReferences.Where(reference => stubIds.Contains(reference.ProjectId))
                .ToList()
        )
        {
            solution = solution.RemoveProjectReference(projectId, stubRef);
        }

        solution = FSharpProjectSymbols.WithDocumentedOutput(solution, projectId, dll);
        project = solution.GetProject(projectId)!;

        // Add the referenced project's output DLL *and its sibling assemblies*.
        // An F# assembly carries a hard dependency on FSharp.Core (and possibly
        // other packages) that sits alongside it in the output directory; without
        // those, Roslyn cannot fully load the F# type and the referenced symbol
        // stays unresolved. Dedup by simple name so framework assemblies already
        // in the compilation are never doubled.
        var outputDir = NativePaths.DirectoryOf(dll);
        if (outputDir.Length == 0)
        {
            return solution;
        }

        foreach (var sibling in Directory.EnumerateFiles(outputDir, "*.dll"))
        {
            if (!AlreadyReferencesSimpleName(solution.GetProject(projectId)!, sibling))
            {
                solution = solution.AddMetadataReference(
                    projectId,
                    FSharpProjectSymbols.Reference(sibling)
                );
            }
        }

        Log.Debug(
            "[CrossLang] Wired {Dll} (+ siblings from {Dir}) into project {Project}",
            NativePaths.NameOf(dll),
            outputDir,
            project.Name
        );
        return solution;
    }

    /// <summary>Whether the project already references an assembly with the same simple name.</summary>
    private static bool AlreadyReferencesSimpleName(Project project, string dll)
    {
        var simpleName = NativePaths.StemOf(dll);
        return project
            .MetadataReferences.OfType<PortableExecutableReference>()
            .Any(reference =>
                reference.FilePath is { } path
                && string.Equals(NativePaths.StemOf(path), simpleName, NativePaths.Comparison)
            );
    }

    private static string NormalizedPath(string path)
    {
        return NativePaths.NormalizeFullPath(path);
    }
}
