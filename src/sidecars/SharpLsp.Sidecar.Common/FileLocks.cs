using System.Diagnostics;

namespace SharpLsp.Sidecar.Common;

/// <summary>
/// Waits out a peer process briefly holding a file: a concurrent <c>dotnet list</c>
/// or MSBuild evaluation on Windows, a restore lock everywhere. Only lock contention
/// is retried; every other I/O failure surfaces at once.
/// </summary>
public static class FileLocks
{
    private static readonly TimeSpan Poll = TimeSpan.FromMilliseconds(50);

    /// <summary>
    /// Runs <paramref name="action"/>, retrying while another process holds the file,
    /// until <paramref name="timeout"/> elapses.
    /// </summary>
    public static async Task<T> RetryWhileLockedAsync<T>(
        Func<T> action,
        TimeSpan timeout,
        CancellationToken ct
    )
    {
        var elapsed = Stopwatch.StartNew();
        while (true)
        {
            ct.ThrowIfCancellationRequested();
            try
            {
                return action();
            }
            catch (Exception exception) when (IsContention(exception) && elapsed.Elapsed < timeout)
            {
                await Task.Delay(Poll, ct).ConfigureAwait(false);
            }
        }
    }

    /// <summary>
    /// Only a peer holding the file is worth retrying. .NET exposes the POSIX errno
    /// (EAGAIN 11/35, EACCES 13) or Win32 error (sharing 32, lock 33) in the low HResult word.
    /// MSBuild wraps the I/O failure, so the whole inner chain is searched.
    /// </summary>
    private static bool IsContention(Exception? exception)
    {
        return exception switch
        {
            null => false,
            IOException io when (io.HResult & 0xFFFF) is 11 or 13 or 32 or 33 or 35 => true,
            _ => IsContention(exception.InnerException),
        };
    }
}
