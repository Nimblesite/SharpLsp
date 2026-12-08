using System.Runtime.InteropServices;

namespace SharpLsp.Sidecar.Common.Supervision;

/// <summary>Terminates an abandoned Unix compiler group. [SIDECAR-PROCESS-TREE]</summary>
internal static partial class UnixProcessGroup
{
    private const int SigKill = 9;

    internal static void TerminateIfAbandoned(int hostPid)
    {
        if (!OperatingSystem.IsLinux() && !OperatingSystem.IsMacOS())
        {
            return;
        }

        var pid = Environment.ProcessId;
        if (NativeMethods.GroupId() == pid && NativeMethods.ParentId() != hostPid)
        {
            _ = NativeMethods.Kill(-pid, SigKill);
        }
    }

    private static partial class NativeMethods
    {
        [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories)]
        [LibraryImport("libc", EntryPoint = "getpgrp")]
        internal static partial int GroupId();

        [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories)]
        [LibraryImport("libc", EntryPoint = "getppid")]
        internal static partial int ParentId();

        [DefaultDllImportSearchPaths(DllImportSearchPath.SafeDirectories)]
        [LibraryImport("libc", EntryPoint = "kill")]
        internal static partial int Kill(int pid, int signal);
    }
}
