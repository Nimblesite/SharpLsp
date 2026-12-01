using System.Runtime;

namespace SharpLsp.Sidecar.Common.Supervision;

/// <summary>
/// What a sidecar had allocated, in total, at its last check and at its last compaction.
/// </summary>
public readonly record struct Settling(long SeenBytes, long CompactedBytes);

/// <summary>
/// Hands a sidecar's memory back once it goes quiet. Loading and warming a workspace leave
/// the oldest generation full of dead compiler data, and an idle sidecar never allocates
/// enough to trigger the collection that would free it.
/// Implements [SIDECAR-PROCESS-MEMORY] (GitHub #566).
/// </summary>
public static class QuietCompaction
{
    /// <summary>
    /// Allocation between two checks below this is a quiet sidecar: idle polling
    /// allocates under a megabyte per check.
    /// </summary>
    public const long QuietBytes = 16L * 1024 * 1024;

    /// <summary>Allocation since the last compaction that makes another worth its pause.</summary>
    public const long WorthBytes = 256L * 1024 * 1024;

    private static readonly TimeSpan Interval = TimeSpan.FromSeconds(30);

    /// <summary>
    /// Collect and compact every generation, handing the freed memory back to the OS.
    /// </summary>
    public static void Compact()
    {
        GCSettings.LargeObjectHeapCompactionMode = GCLargeObjectHeapCompactionMode.CompactOnce;
        GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
    }

    /// <summary>
    /// One check of how much the sidecar has <paramref name="allocated"/> in total: the
    /// first quiet check after a burst of work runs <paramref name="compact"/>.
    /// </summary>
    public static Settling Settle(Settling settling, long allocated, Action compact)
    {
        ArgumentNullException.ThrowIfNull(compact);
        var quiet = allocated - settling.SeenBytes < QuietBytes;
        var worth = allocated - settling.CompactedBytes >= WorthBytes;
        if (!quiet || !worth)
        {
            return settling with { SeenBytes = allocated };
        }

        compact();
        return new Settling(allocated, allocated);
    }

    /// <summary>Check every 30 s for the life of the returned timer.</summary>
    public static IDisposable Start()
    {
        var settling = default(Settling);
        return new Timer(
            _ => settling = Settle(settling, GC.GetTotalAllocatedBytes(precise: false), Compact),
            null,
            Interval,
            Interval
        );
    }
}
