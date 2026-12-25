using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.MSBuild;
using Serilog;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Letting go of a solution of projects. The host opens a folder again whenever its
/// projects change; when the last one left, moved away or deleted, the folder holds
/// no project and the open succeeds without loading anything. What was loaded from
/// that folder before must go with it, or sources that no longer exist stay listed
/// and their findings are published again (#636).
/// Implements [DIAG-PUSH-GATE] and [SIDECAR-PROCESS-MEMORY].
/// </summary>
internal sealed partial class WorkspaceManager
{
    /// <summary>
    /// Let go of the solution of projects this manager holds, when it holds one:
    /// the solution, its MSBuild workspace and BuildHost, its restore failures,
    /// its pending actions and the loose apps loaded beside it. A manager that
    /// holds no MSBuild workspace keeps what it has: a folder that never had a
    /// project keeps the loose apps opened in it.
    /// </summary>
    private async Task UnloadProjectsAsync(string path, CancellationToken ct)
    {
        if (_state.Workspace.Value is null)
        {
            return;
        }

        await ResetProjectlessStateAsync(ct).ConfigureAwait(false);
        var (workspace, failures) = await DetachSolutionAsync(ct).ConfigureAwait(false);
        failures?.Dispose();
        workspace?.Dispose();
        Log.Information("Unloaded the solution: {Path} holds no project any more", path);
    }

    /// <summary>Empty every slot the loaded solution fills, handing back what must be disposed.</summary>
    private async Task<(MSBuildWorkspace?, WorkspaceEventRegistration?)> DetachSolutionAsync(
        CancellationToken ct
    )
    {
        await _solutionMutationLock.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            var held = (_state.Workspace.Value, _state.WorkspaceFailures.Value);
            _state.Workspace.Value = null;
            _state.WorkspaceFailures.Value = null;
            _state.RestoreFailures.Value = null;
            _state.Solution.Value = null;
            _state.Actions.Withdraw();
            _state.RazorActions.Clear();
            return held;
        }
        finally
        {
            _ = _solutionMutationLock.Release();
        }
    }
}
