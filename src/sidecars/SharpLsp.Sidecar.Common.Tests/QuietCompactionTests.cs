using System.Runtime.CompilerServices;
using SharpLsp.Sidecar.Common.Supervision;

namespace SharpLsp.Sidecar.Common.Tests;

/// <summary>
/// Loading and warming a workspace leaves hundreds of megabytes of dead compiler data in
/// the oldest generation, and an idle sidecar allocates too little to ever trigger the
/// collection that would free it (1.5 GB committed for 730 MB live). Once it goes quiet
/// after a burst of work, a sidecar compacts once and hands the memory back.
/// Implements [SIDECAR-PROCESS-MEMORY] (GitHub #566).
/// </summary>
public sealed class QuietCompactionTests
{
    private const long Mb = 1024L * 1024L;

    [Fact]
    public void A_sidecar_that_goes_quiet_after_a_burst_of_work_compacts_its_heap_once()
    {
        var compactions = new List<long>();
        Settling Tick(Settling settling, long allocated)
        {
            return QuietCompaction.Settle(settling, allocated, () => compactions.Add(allocated));
        }

        // Interaction 1 — while the workspace loads, every check sees fresh allocation: no pause.
        var loading = Tick(default, 900 * Mb);
        var stillLoading = Tick(loading, 1800 * Mb);
        Assert.Empty(compactions);
        Assert.Equal(new Settling(1800 * Mb, 0), stillLoading);
        Assert.True(
            QuietCompaction.QuietBytes < 900 * Mb,
            "a loading sidecar is never mistaken for a quiet one"
        );

        // Interaction 2 — the first quiet check after the burst compacts, and only that one.
        var quiet = Tick(stillLoading, 1801 * Mb);
        Assert.Equal([1801 * Mb], compactions);
        Assert.Equal(new Settling(1801 * Mb, 1801 * Mb), quiet);
        var idle = Tick(Tick(quiet, 1802 * Mb), 1803 * Mb);
        _ = Assert.Single(compactions);
        Assert.Equal(1801 * Mb, idle.CompactedBytes);

        // Interaction 3 — light editing is not worth a pause; another burst then quiet is.
        var edited = Tick(Tick(idle, 1900 * Mb), 1901 * Mb);
        _ = Assert.Single(compactions);
        Assert.True(
            (1901 * Mb) - edited.CompactedBytes < QuietCompaction.WorthBytes,
            "a little garbage is left to the collector"
        );
        var again = Tick(Tick(edited, 2600 * Mb), 2601 * Mb);
        Assert.Equal([1801 * Mb, 2601 * Mb], compactions);
        Assert.Equal(2601 * Mb, again.CompactedBytes);
    }

    [Fact]
    public void Compacting_frees_dead_data_stranded_in_the_oldest_generation()
    {
        // Interaction 1 — nothing collects the oldest generation while the sidecar idles.
        var stranded = StrandedInOldestGeneration();
        Assert.True(stranded.IsAlive, "the dead data is still held by the heap");
        var before = GC.CollectionCount(GC.MaxGeneration);

        // Interaction 2 — a quiet check after enough allocation runs the real compaction.
        var settled = QuietCompaction.Settle(
            new Settling(0, -QuietCompaction.WorthBytes),
            0,
            QuietCompaction.Compact
        );
        Assert.Equal(new Settling(0, 0), settled);
        Assert.True(
            GC.CollectionCount(GC.MaxGeneration) > before,
            "compacting collects the oldest generation"
        );
        Assert.False(stranded.IsAlive, "the stranded data is freed");

        // Interaction 3 — the running timer is disposable and leaves the process serving.
        using (QuietCompaction.Start())
        {
            Assert.True(GC.GetGCMemoryInfo().TotalCommittedBytes > 0, "the heap is still there");
        }
    }

    /// A weak handle on 32 MB that survived into the oldest generation and then died there,
    /// as a warm-up's intermediate compiler data does. Not inlined, so no local of the
    /// calling test keeps it alive.
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference StrandedInOldestGeneration()
    {
        var data = Enumerable.Range(0, 512).Select(_ => new byte[65536]).ToArray();
        GC.Collect();
        GC.Collect();
        Assert.Equal(GC.MaxGeneration, GC.GetGeneration(data));
        return new WeakReference(data);
    }
}
