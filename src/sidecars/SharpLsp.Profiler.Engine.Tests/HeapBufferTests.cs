// Unit tests for the buffer a heap snapshot asks the runtime for. Implements
// [PROFILER-SHARED-LIBRARY-ENGINE-HEAP]: the first buffer follows the target's memory, a
// capture that dropped events is repeated with twice the buffer, and only the
// ceiling refuses a heap.
using Xunit;

namespace SharpLsp.Profiler.Engine.Tests;

public sealed class HeapBufferTests
{
    private const long MB = 1L << 20;
    private const long GB = 1L << 30;

    [Theory]
    // A small target still gets the floor: the buffer is committed only as events fill it.
    [InlineData(0L, 16384, 1024)]
    [InlineData(70 * MB, 16384, 1024)]
    [InlineData(1024 * MB, 16384, 1024)]
    // The 2.8 GB language server whose snapshot the fixed 1024 MB buffer refused.
    [InlineData(2867 * MB, 16384, 2867)]
    [InlineData(8 * GB, 16384, 8192)]
    // Never above the ceiling, however much the target holds.
    [InlineData(8 * GB, 4096, 4096)]
    [InlineData(64 * GB, 16384, 16384)]
    [InlineData(long.MaxValue, 16384, 16384)]
    public void TheFirstBufferIsTheTargetsMemoryWithinTheFloorAndTheCeiling(
        long targetBytes,
        int ceilingMB,
        int expected
    )
    {
        var first = HeapBuffer.First(null, targetBytes, ceilingMB);

        Assert.Equal(expected, first);
        Assert.InRange(first, 1, ceilingMB);
        Assert.True(first >= Math.Min(HeapBuffer.FloorMB, ceilingMB));
    }

    [Theory]
    [InlineData(1, 0L, 16384, 1)]
    [InlineData(1, 8 * GB, 16384, 1)]
    [InlineData(256, 2867 * MB, 16384, 256)]
    [InlineData(4096, 0L, 16384, 4096)]
    // A ceiling below the request wins: the caller never gets more than it allowed.
    [InlineData(8, 0L, 1, 1)]
    [InlineData(4096, 8 * GB, 2048, 2048)]
    public void ARequestedFirstBufferIsUsedAsAskedUpToTheCeiling(
        int requestedMB,
        long targetBytes,
        int ceilingMB,
        int expected
    )
    {
        var first = HeapBuffer.First(requestedMB, targetBytes, ceilingMB);

        Assert.Equal(expected, first);
        Assert.Equal(Math.Min(requestedMB, ceilingMB), first);
        Assert.True(first <= ceilingMB);
    }

    [Theory]
    [InlineData(1, 16384, 2)]
    [InlineData(2, 16384, 4)]
    [InlineData(1024, 16384, 2048)]
    [InlineData(2867, 16384, 5734)]
    [InlineData(8192, 16384, 16384)]
    // The last step stops at the ceiling instead of passing it.
    [InlineData(1, 1024, 2)]
    [InlineData(600, 1024, 1024)]
    [InlineData(10000, 16384, 16384)]
    [InlineData(int.MaxValue - 1, int.MaxValue, int.MaxValue)]
    public void ACaptureThatDroppedEventsIsRepeatedWithTwiceTheBuffer(
        int bufferMB,
        int ceilingMB,
        int expected
    )
    {
        var next = HeapBuffer.Next(bufferMB, ceilingMB);

        Assert.Equal(expected, next);
        Assert.True(next > bufferMB);
        Assert.True(next <= ceilingMB);
    }

    [Theory]
    [InlineData(1, 1)]
    [InlineData(1024, 1024)]
    [InlineData(16384, 16384)]
    [InlineData(2048, 1024)]
    [InlineData(int.MaxValue, int.MaxValue)]
    public void NoBufferFollowsTheCeiling(int bufferMB, int ceilingMB)
    {
        Assert.Null(HeapBuffer.Next(bufferMB, ceilingMB));
    }

    [Theory]
    [InlineData(
        1,
        16384,
        new[] { 1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384 }
    )]
    [InlineData(1024, 8192, new[] { 1024, 2048, 4096, 8192 })]
    [InlineData(2867, 8192, new[] { 2867, 5734, 8192 })]
    [InlineData(1, 1, new[] { 1 })]
    [InlineData(3, 20, new[] { 3, 6, 12, 20 })]
    public void RepeatedCapturesClimbToTheCeilingAndStop(int firstMB, int ceilingMB, int[] expected)
    {
        List<int> buffers = [firstMB];
        while (HeapBuffer.Next(buffers[^1], ceilingMB) is { } next)
        {
            buffers.Add(next);
        }

        Assert.Equal(expected, buffers);
        Assert.Equal(ceilingMB, buffers[^1]);
        Assert.Equal(buffers.Order(), buffers);
        Assert.Equal(buffers.Count, buffers.Distinct().Count());
    }

    [Theory]
    // Half the machine's memory.
    [InlineData(8 * GB, 4096)]
    [InlineData(16 * GB, 8192)]
    [InlineData(24 * GB, 12288)]
    [InlineData(32 * GB, 16384)]
    // Never below the floor, never above the largest ceiling.
    [InlineData(0L, 1024)]
    [InlineData(1 * GB, 1024)]
    [InlineData(2 * GB, 1024)]
    [InlineData(64 * GB, 16384)]
    [InlineData(long.MaxValue, 16384)]
    public void TheCeilingIsHalfTheMachineWithinItsBounds(long machineBytes, int expected)
    {
        var ceiling = HeapBuffer.Ceiling(machineBytes);

        Assert.Equal(expected, ceiling);
        Assert.InRange(ceiling, HeapBuffer.FloorMB, 16 * 1024);
        Assert.Equal(ceiling, HeapBuffer.First(null, long.MaxValue, ceiling));
        Assert.Null(HeapBuffer.Next(ceiling, ceiling));
    }

    [Theory]
    [InlineData(13901L, 1024)]
    [InlineData(171L, 1)]
    [InlineData(1L, 16384)]
    public void ARefusedHeapNamesTheDroppedEventsAndTheBufferThatFilled(long lost, int bufferMB)
    {
        var message = HeapCapture.TooLarge(lost, bufferMB);

        Assert.StartsWith(
            "The heap is too large to capture completely",
            message,
            StringComparison.Ordinal
        );
        Assert.Contains($"dropped {lost} heap events", message, StringComparison.Ordinal);
        Assert.Contains(
            $"the {bufferMB} MB capture buffer filled",
            message,
            StringComparison.Ordinal
        );
        Assert.EndsWith("so none was kept.", message, StringComparison.Ordinal);
    }

    [Theory]
    // Dropped events always mean another capture, whatever ended the wait.
    [InlineData(nameof(SessionEnd.Watched), 1L, true, true)]
    [InlineData(nameof(SessionEnd.Abandoned), 13901L, false, true)]
    [InlineData(nameof(SessionEnd.DeadlinePassed), 2L, false, true)]
    // A silent walk that dropped nothing may only have been starved of time.
    [InlineData(nameof(SessionEnd.Abandoned), 0L, false, true)]
    // Its end arrived while the session was stopping: the heap is whole.
    [InlineData(nameof(SessionEnd.Abandoned), 0L, true, false)]
    [InlineData(nameof(SessionEnd.Watched), 0L, true, false)]
    // A full deadline or a closed stream is a failure another buffer cannot help.
    [InlineData(nameof(SessionEnd.DeadlinePassed), 0L, false, false)]
    [InlineData(nameof(SessionEnd.StreamEnded), 0L, false, false)]
    public void AnAbandonedOrLossyCaptureIsWorthRepeating(
        string end,
        long lost,
        bool collected,
        bool expected
    )
    {
        var ended = Enum.Parse<SessionEnd>(end);

        Assert.Equal(expected, HeapCapture.WorthRepeating(ended, lost, collected));
        Assert.True(HeapCapture.WorthRepeating(ended, lost + 1, collected));
        Assert.False(HeapCapture.WorthRepeating(SessionEnd.Watched, 0, collected));
    }

    [Fact]
    public void ARefusalAtTheCeilingBlamesTheBufferOnlyWhenEventsWereDropped()
    {
        var full = HeapCapture.Refused(171, 1024);
        var silent = HeapCapture.Refused(0, 1024);

        _ = Assert.IsType<InvalidOperationException>(full);
        Assert.Equal(HeapCapture.TooLarge(171, 1024), full.Message);
        _ = Assert.IsType<TimeoutException>(silent);
        Assert.Contains("the heap snapshot collection", silent.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("too large", silent.Message, StringComparison.Ordinal);
    }

    [Theory]
    // Silent for longer than the quiet period: the end of the walk was dropped.
    [InlineData(1_000L, 6_001L, 5, true)]
    [InlineData(1_000L, 60_000L, 5, true)]
    [InlineData(1L, 2L, 0, true)]
    // Still within it: the walk may only be between two reports.
    [InlineData(1_000L, 1_000L, 5, false)]
    [InlineData(1_000L, 5_999L, 5, false)]
    [InlineData(1_000L, 6_000L, 5, false)]
    public void AWalkThatBeganAndFellSilentIsStalled(
        long touched,
        long now,
        int quietSeconds,
        bool expected
    )
    {
        var walk = new WalkClock();
        walk.Touch(touched);

        Assert.Equal(expected, walk.Stalled(now, TimeSpan.FromSeconds(quietSeconds)));
        Assert.False(walk.Stalled(touched, TimeSpan.FromSeconds(quietSeconds)));
        walk.Touch(now);
        Assert.False(walk.Stalled(now, TimeSpan.FromSeconds(quietSeconds)));
    }

    [Theory]
    [InlineData(0L)]
    [InlineData(5_000L)]
    [InlineData(long.MaxValue)]
    public void AWalkThatNeverBeganIsNeverStalled(long now)
    {
        var walk = new WalkClock();

        Assert.False(walk.Stalled(now, TimeSpan.Zero));
        Assert.False(walk.Stalled(now, TimeSpan.FromSeconds(5)));
        Assert.False(walk.Stalled(now, TimeSpan.FromDays(1)));
    }

    [Fact]
    public void SubBlockHeadersNeverArmTheWalkClockWhileFullBlocksArmAndStall()
    {
        var walk = new WalkClock();
        var quiet = TimeSpan.FromSeconds(5);

        walk.RecordBytes(0, 100);
        walk.RecordBytes(-1, 100);
        walk.RecordBytes(34, 100);
        walk.RecordBytes(WalkClock.StreamBlockBytes - 35, 200);
        Assert.False(walk.Stalled(10_000, quiet));

        // One more byte crosses the 64 KiB EventPipe block threshold and arms the clock.
        walk.RecordBytes(1, 1_000);
        Assert.False(walk.Stalled(6_000, quiet));
        Assert.True(walk.Stalled(6_001, quiet));

        // Sub-block background trickle must not reset the stall deadline.
        walk.RecordBytes(512, 4_000);
        Assert.True(walk.Stalled(6_001, quiet));

        // Another full block advances the clock so active streaming never falsely stalls.
        walk.RecordBytes(WalkClock.StreamBlockBytes, 5_500);
        Assert.False(walk.Stalled(10_500, quiet));
        Assert.True(walk.Stalled(10_501, quiet));
    }

    [Fact]
    public void WalkStreamForwardsEveryReadOverloadAndDrivesWalkClock()
    {
        var payload = new byte[WalkClock.StreamBlockBytes + 64];
        for (var i = 0; i < payload.Length; i++)
        {
            payload[i] = (byte)(i % 251);
        }
        using var inner = new MemoryStream(payload);
        var walk = new WalkClock();
        var now = 1_000L;
        using var stream = new WalkStream(inner, walk, () => now);
        var quiet = TimeSpan.FromSeconds(5);

        Assert.True(stream.CanRead);
        Assert.False(stream.CanSeek);
        Assert.False(stream.CanWrite);

        var head = new byte[32];
        Assert.Equal(32, stream.Read(head, 0, head.Length));
        Assert.Equal(payload[..32], head);
        Assert.False(walk.Stalled(20_000, quiet));

        var single = stream.ReadByte();
        Assert.Equal(payload[32], single);
        Assert.False(walk.Stalled(20_000, quiet));

        now = 2_000L;
        var rest = new byte[WalkClock.StreamBlockBytes];
        Assert.Equal(rest.Length, stream.Read(rest.AsSpan()));
        Assert.Equal(payload[33..(33 + rest.Length)], rest);
        Assert.False(walk.Stalled(7_000, quiet));
        Assert.True(walk.Stalled(7_001, quiet));

        // Drain to EOF and verify ReadByte returns -1 without touching the clock.
        now = 9_000L;
        while (stream.ReadByte() >= 0) { }
        Assert.Equal(-1, stream.ReadByte());
        Assert.True(walk.Stalled(7_001, quiet));
    }
}
