using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Serilog;
using SharpLsp.Sidecar.Common;
using FileBasedProjectResult = Outcome.Result<
    SharpLsp.Sidecar.CSharp.Workspace.ResolvedFileBasedProject,
    string
>;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Why a file-based root is still on tier-2 BCL references, and whether the
/// tier-1 restore that would replace it is still running.
/// <paramref name="IsPending"/> is the machine-readable form of that state —
/// the editor client polls on it, so it must never be inferred from message
/// text. Implements [SCRIPT-FILEBASED-REFERENCES-FALLBACK].
/// </summary>
internal sealed record ProjectlessDegradation(string Reason, bool IsPending);

/// <summary>The root a running package restore updates, and the edit it was started for.</summary>
internal sealed record PackageResolution(string Root, long Generation);

/// <summary>
/// Manages immediate file-based fallback and generation-safe background MSBuild upgrades.
/// Implements [SCRIPT-FILEBASED-REFERENCES-FALLBACK].
/// </summary>
internal sealed partial class WorkspaceManager
{
    /// <summary>How long Dispose waits for cancelled restores to exit.</summary>
    private static readonly TimeSpan ResolutionDrainTimeout = TimeSpan.FromSeconds(15);

    private async Task PrepareProjectlessRootAsync(string rootPath, CancellationToken ct)
    {
        rootPath = NormalizeRootPath(rootPath);
        await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            _state.PackageGenerations.Remove(rootPath);
            _state.Degradations.Remove(rootPath);
            _state.Packages.Remove(rootPath);
            _state.Directives.Remove(rootPath);
            RemoveExistingProjectlessRoot(rootPath);
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }
    }

    /// <summary>
    /// Drop the project a root already owns, so reopening it replaces rather than duplicates.
    /// </summary>
    /// <remarks>
    /// Scoped to THIS root by file path, and applied to <c>_state.Solution.Value</c> — the one
    /// authority. Removing from <c>_state.AdhocWorkspace.Value</c> instead left the removal
    /// invisible to everything that reads the solution, and made the workspace a
    /// second, silently diverging copy of the loaded set. Issue #294.
    /// </remarks>
    private void RemoveExistingProjectlessRoot(string rootPath)
    {
        var project = _state.Solution.Value?.Projects.FirstOrDefault(candidate =>
            candidate.FilePath is not null
            && NativePaths.Comparer.Equals(NormalizeRootPath(candidate.FilePath), rootPath)
        );
        if (project is null)
        {
            return;
        }

        _state.Solution.Value = _state.Solution.Value!.RemoveProject(project.Id);
    }

    /// <summary>
    /// A document snapshot paired with the tier-2 degradation notice from the SAME
    /// instant. Captured under <c>_solutionMutationLock</c> — the lock
    /// <see cref="ApplyPackageReferencesAsync"/> holds while it swaps the restored
    /// references and clears the notice — so a diagnostics answer can never pair a
    /// pre-upgrade compilation (package errors present) with a post-upgrade notice
    /// state (notice absent). The editor host stops republishing the moment an
    /// answer arrives without the pending notice, so one torn pair strands the
    /// tier-2 placeholder's phantom CS0246s on screen for the life of the document.
    /// Implements [SCRIPT-FILEBASED-REFERENCES-FALLBACK].
    /// </summary>
    private sealed record DiagnosticsState(Document? Document, ProjectlessDegradation? Degradation);

    private async Task<DiagnosticsState> CaptureDiagnosticsStateAsync(
        string filePath,
        CancellationToken ct
    )
    {
        await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var document = await FindDocumentAsync(filePath, ct).ConfigureAwait(false);
            return new DiagnosticsState(document, DegradationFor(document, filePath));
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }
    }

    private ProjectlessDegradation? DegradationFor(Document? document, string filePath)
    {
        return
            document is not null
            && _state.Degradations.Value.TryGetValue(
                ProjectRootPath(document.Project, filePath),
                out var degradation
            )
            ? degradation
            : null;
    }

    /// <summary>Never return a guessed semantic answer from unresolved references. [DIAG-RESTORE]</summary>
    private async Task<DiagnosticsState> CaptureSettledDiagnosticsStateAsync(
        string filePath,
        CancellationToken ct
    )
    {
        while (true)
        {
            var state = await CaptureDiagnosticsStateAsync(filePath, ct).ConfigureAwait(false);
            if (state.Degradation is not { IsPending: true } || state.Document is null)
            {
                return state;
            }

            if (ResolutionFor(state.Document, filePath) is { } resolution)
            {
                await resolution.WaitAsync(ct).ConfigureAwait(false);
            }
        }
    }

    private Task? ResolutionFor(Document document, string filePath)
    {
        var root = ProjectRootPath(document.Project, filePath);
        return _state.PackageGenerations.Value.TryGetValue(root, out var generation)
            ? _state
                .PackageResolutions.Value.FirstOrDefault(entry =>
                    entry.Value.Generation == generation
                    && _state.Paths.Equals(entry.Value.Root, root)
                )
                .Key
            : null;
    }

    private bool ProjectModelChanged(string rootPath, Closure closure)
    {
        return !_state.Packages.Value.TryGetValue(rootPath, out var packages)
            || !closure.Packages.SequenceEqual(packages)
            || !_state.Directives.Value.TryGetValue(rootPath, out var directives)
            || !closure.Directives.SequenceEqual(directives);
    }

    private void StartPackageResolution(
        ProjectlessKind kind,
        string rootPath,
        ProjectId projectId,
        Closure closure,
        TimeSpan debounce
    )
    {
        rootPath = NormalizeRootPath(rootPath);
        var generation = _state.LastPackageGeneration.Advance();
        _state.PackageGenerations.Set(rootPath, generation);
        _state.Packages.Set(rootPath, closure.Packages);
        _state.Directives.Set(rootPath, closure.Directives);
        if (kind != ProjectlessKind.FileBasedApp)
        {
            _state.Degradations.Remove(rootPath);
            return;
        }

        _state.Degradations.Set(
            rootPath,
            new ProjectlessDegradation(PendingEvaluationReason(closure.Packages), IsPending: true)
        );
        Log.Debug(
            "File-based package resolution started for {Root} "
                + "(generation {Generation}, {PackageCount} package(s))",
            rootPath,
            generation,
            closure.Packages.Count
        );
        TrackPackageResolution(
            rootPath,
            generation,
            ResolveAndUpgradeAsync(rootPath, projectId, closure, (generation, debounce))
        );
    }

    private void TrackPackageResolution(string rootPath, long generation, Task resolution)
    {
        _state.PackageResolutions.Set(resolution, new PackageResolution(rootPath, generation));
        _ = resolution.ContinueWith(
            finished => _state.PackageResolutions.Remove(finished),
            CancellationToken.None,
            TaskContinuationOptions.ExecuteSynchronously,
            TaskScheduler.Default
        );
    }

    /// <summary>
    /// Wait out every cancelled resolution. Its <c>dotnet restore</c> runs in the app's folder,
    /// and Windows refuses to delete a folder a live process stands in, so returning before
    /// the restore exits leaves the user's folder locked. Implements [SCRIPT-LIFECYCLE].
    /// </summary>
    private void DrainPackageResolutions()
    {
        var pending = _state.PackageResolutions.Value.Keys.ToArray();
        var drained = Task.WhenAll(pending)
            .ContinueWith(static _ => { }, TaskScheduler.Default)
            .Wait(ResolutionDrainTimeout);
        if (!drained)
        {
            Log.Warning(
                "Disposed with {Count} file-based package resolution(s) still running",
                pending.Length
            );
        }
    }

    /// <summary>
    /// Restore once a turn is free. Null when a later edit of the directives superseded this
    /// one while its debounce window was open or it waited for a turn: its packages are never
    /// restored. Implements [SCRIPT-RELOAD], [SCRIPT-FILEBASED-REFERENCES-TURNS].
    /// </summary>
    private async Task<FileBasedProjectResult?> RestoreInTurnAsync(
        string rootPath,
        Closure closure,
        long generation,
        CancellationToken ct
    )
    {
        await _restoreTurns.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            if (!IsCurrentPackageResolution(rootPath, generation))
            {
                return null;
            }

            _ = _state.PackageRestores.Advance();
            return await FileBasedPackageResolver
                .ResolveAsync(_state, closure, rootPath, generation, ct)
                .ConfigureAwait(false);
        }
        finally
        {
            _ = _restoreTurns.Release();
        }
    }

    private async Task ResolveAndUpgradeAsync(
        string rootPath,
        ProjectId projectId,
        Closure closure,
        (long Generation, TimeSpan Debounce) edit
    )
    {
        var ct = _state.PackageCancellation.Value.Token;
        var generation = edit.Generation;
        try
        {
            await Task.Delay(edit.Debounce, ct).ConfigureAwait(false);
            var resolution = await RestoreInTurnAsync(rootPath, closure, generation, ct)
                .ConfigureAwait(false);
            if (resolution is null)
            {
                return;
            }

            await resolution
                .Match(
                    project =>
                        ApplyPackageReferencesAsync(rootPath, projectId, project, generation, ct),
                    reason => TrackPackageFailureAsync(rootPath, generation, reason, ct)
                )
                .ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested)
        {
            Log.Debug("Cancelled file-based package resolution for {Root}", rootPath);
        }
        catch (Exception exception)
        {
            await TrackPackageFailureAsync(rootPath, generation, exception.Message, ct)
                .ConfigureAwait(false);
        }
    }

    private async Task ApplyPackageReferencesAsync(
        string rootPath,
        ProjectId projectId,
        ResolvedFileBasedProject resolved,
        long generation,
        CancellationToken ct
    )
    {
        await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            if (!IsCurrentPackageResolution(rootPath, generation) || _state.Solution.Value is null)
            {
                return;
            }

            var project = _state.Solution.Value.GetProject(projectId);
            if (project is null)
            {
                return;
            }

            var nextProject = project
                .WithMetadataReferences(resolved.References)
                .WithCompilationOptions(resolved.CompilationOptions)
                .WithParseOptions(TierOneParseOptions(resolved.ParseOptions));
            var nextSolution = nextProject.Solution;
            Log.Information(
                "File-based restore settled for {Root} (generation {Generation}): "
                    + "{ReferenceCount} reference(s) applied",
                rootPath,
                generation,
                resolved.References.Count
            );
            _state.Solution.Value = nextSolution;
            _state.Degradations.Remove(rootPath);
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }

        await NotifyDiagnosticsChangedAsync(ct).ConfigureAwait(false);
    }

    /// <summary>
    /// Record a terminal restore failure, but only while this generation is still
    /// current — checked UNDER the mutation lock. An unlocked check-then-write lets a
    /// stale generation's failure overwrite the pending notice a newer directive edit
    /// just installed, and a non-pending notice stops the host's republish loop while
    /// that newer restore is still in flight. Implements
    /// [SCRIPT-FILEBASED-REFERENCES-FALLBACK].
    /// </summary>
    private async Task TrackPackageFailureAsync(
        string rootPath,
        long generation,
        string reason,
        CancellationToken ct
    )
    {
        try
        {
            await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
        }
        catch (Exception blocked)
            when (blocked is OperationCanceledException or ObjectDisposedException)
        {
            return; // A workspace reset or disposal is clearing the projectless state anyway.
        }

        try
        {
            RecordPackageFailure(rootPath, generation, reason);
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }

        await NotifyDiagnosticsChangedAsync(ct).ConfigureAwait(false);
    }

    /// <summary>Invalidate the host's Salsa inputs after restore commits. [DIAG-IPC-REFRESH]</summary>
    private async Task NotifyDiagnosticsChangedAsync(CancellationToken ct)
    {
        if (_diagnosticsChanged is not { } changed)
        {
            return;
        }

        var result = await changed(ct).ConfigureAwait(false);
        if (result.IsError)
        {
            Log.Warning("Diagnostic invalidation delivery failed");
        }
    }

    private void RecordPackageFailure(string rootPath, long generation, string reason)
    {
        if (!IsCurrentPackageResolution(rootPath, generation))
        {
            return;
        }

        _state.Degradations.Set(rootPath, new ProjectlessDegradation(reason, IsPending: false));
        Log.Warning("File-based package restore degraded to BCL references: {Reason}", reason);
    }

    private bool IsCurrentPackageResolution(string rootPath, long generation)
    {
        return _state.PackageGenerations.Value.TryGetValue(rootPath, out var current)
            && current == generation;
    }

    private static ImmutableArray<PortableExecutableReference> BasicReferences()
    {
        return Basic.Reference.Assemblies.Net100.References.All;
    }

    private static string ProjectRootPath(Project project, string fallback)
    {
        return NormalizeRootPath(project.FilePath ?? fallback);
    }

    private static string NormalizeRootPath(string path)
    {
        return NativePaths.NormalizeFullPath(path);
    }

    private static string DescribePackages(IEnumerable<PackageRef> packages)
    {
        return string.Join(
            ", ",
            packages.Select(package =>
                string.IsNullOrEmpty(package.Version)
                    ? package.Name
                    : $"{package.Name}@{package.Version}"
            )
        );
    }

    private static string PendingEvaluationReason(IReadOnlyList<PackageRef> packages)
    {
        return packages.Count == 0
            ? "MSBuild evaluation is pending."
            : $"Restore pending for {DescribePackages(packages)}.";
    }

    private static CSharpParseOptions TierOneParseOptions(CSharpParseOptions options)
    {
        return options
            .WithKind(SourceCodeKind.Regular)
            .WithFeatures([new KeyValuePair<string, string>("FileBasedProgram", "true")]);
    }

    private async Task ResetProjectlessStateAsync(CancellationToken ct)
    {
        await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            _state.PackageGenerations.Clear();
            _state.Packages.Clear();
            _state.Directives.Clear();
            _state.Degradations.Clear();
            await _state.PackageCancellation.Value.CancelAsync().ConfigureAwait(false);
            _state.PackageCancellation.Value.Dispose();
            _state.PackageCancellation.Value = new CancellationTokenSource();
            _state.AdhocWorkspace.Value?.Dispose();
            _state.AdhocWorkspace.Value = null;
            _state.IsProjectless.Value = false;
            _state.IsProjectlessDirectory.Value = false;
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }
    }
}
