namespace SharpLsp.Sidecar.CSharp.Workspace;

internal sealed partial class WorkspaceManager
{
    /// <summary>Only explicit workspace loads may restore stale SDK assets. [DIAG-RESTORE]</summary>
    internal bool AutoRestoreOnOpen
    {
        get => _state.AutoRestoreOnOpen.Value;
        set => _state.AutoRestoreOnOpen.Value = value;
    }

    /// <summary>
    /// How long a file-based app's directive edit waits before its packages are restored, so a
    /// directive typed keystroke by keystroke restores once (<c>server.debounce_ms</c>).
    /// Implements [SCRIPT-RELOAD].
    /// </summary>
    internal TimeSpan DirectiveReloadDebounce
    {
        get => _state.DirectiveReloadDebounce.Value;
        set => _state.DirectiveReloadDebounce.Value = value;
    }

    /// <summary>Times the debounce window. [SCRIPT-RELOAD]</summary>
    internal TimeProvider Clock { get; init; } = TimeProvider.System;

    /// <summary>File-based package restores begun since this workspace was created.</summary>
    internal long PackageRestores => _state.PackageRestores.Value;
}
