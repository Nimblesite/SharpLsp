// Unit tests for how an EventPipe session's run ends. Implements
// [PROF-DOTNET-HEAP-CAPTURE] and [PROF-DOTNET-GC]: the run ends when the watcher
// sees its collection, when the stream ends because the target took the session
// with it, or at the deadline, and only a session still streaming is stopped.
using Xunit;

namespace SharpLsp.Profiler.Engine.Tests;

public sealed class SessionRunTests
{
    /// <summary>Long enough that nothing here reaches it unless the run waits for a watcher that cannot finish.</summary>
    private static readonly TimeSpan Bounded = TimeSpan.FromSeconds(5);

    [Fact]
    public void AStreamThatEndsBeforeTheWatcherEndsTheRunWithoutStoppingTheSession()
    {
        using var done = new ManualResetEvent(false);
        var stops = new Stops();

        var end = SessionRun.Await(done, Task.CompletedTask, stops.Stop, Bounded);

        Assert.Equal(SessionEnd.StreamEnded, end);
        Assert.Equal(0, stops.Count);
        Assert.False(done.WaitOne(0));
    }

    [Fact]
    public void AStreamThatFailsBeforeTheWatcherEndsTheRunWithoutStoppingTheSession()
    {
        using var done = new ManualResetEvent(false);
        var stops = new Stops();
        var broken = Task.FromException(new EndOfStreamException("the target exited"));

        var end = SessionRun.Await(done, broken, stops.Stop, Bounded);

        Assert.Equal(SessionEnd.StreamEnded, end);
        Assert.Equal(0, stops.Count);
        Assert.True(broken.IsFaulted);
    }

    [Fact]
    public void AWatcherDoneWhileStreamingStopsTheSessionOnceAndDrainsIt()
    {
        using var done = new ManualResetEvent(true);
        var stream = new TaskCompletionSource();
        var stops = new Stops(stream);

        var end = SessionRun.Await(done, stream.Task, stops.Stop, Bounded);

        Assert.Equal(SessionEnd.Watched, end);
        Assert.Equal(1, stops.Count);
        Assert.True(stream.Task.IsCompletedSuccessfully);
    }

    [Fact]
    public void AWatcherDoneAfterTheStreamEndedLeavesNothingToStop()
    {
        using var done = new ManualResetEvent(true);
        var stops = new Stops();

        var end = SessionRun.Await(done, Task.CompletedTask, stops.Stop, Bounded);

        Assert.Equal(SessionEnd.Watched, end);
        Assert.Equal(0, stops.Count);
    }

    [Fact]
    public void ADeadlineWithNeitherStopsTheStreamingSessionAndSaysSo()
    {
        using var done = new ManualResetEvent(false);
        var stream = new TaskCompletionSource();
        var stops = new Stops(stream);

        var end = SessionRun.Await(done, stream.Task, stops.Stop, TimeSpan.Zero);

        Assert.Equal(SessionEnd.DeadlinePassed, end);
        Assert.Equal(1, stops.Count);
        Assert.True(stream.Task.IsCompletedSuccessfully);
    }

    [Fact]
    public void AStoppedSessionWhoseStreamNeverEndsIsATimeout()
    {
        using var done = new ManualResetEvent(true);
        var endless = new TaskCompletionSource();
        var stops = new Stops();

        var error = Assert.Throws<TimeoutException>(() =>
            SessionRun.Await(done, endless.Task, stops.Stop, TimeSpan.Zero)
        );

        Assert.Equal(1, stops.Count);
        Assert.Contains(
            "did not end after the session was stopped",
            error.Message,
            StringComparison.Ordinal
        );
        Assert.False(endless.Task.IsCompleted);
    }

    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(5)]
    public void ARunAbandonedWhileStreamingStopsTheSessionAtThatPollAndSaysSo(int polls)
    {
        using var done = new ManualResetEvent(false);
        var stream = new TaskCompletionSource();
        var stops = new Stops(stream);
        var asked = 0;

        var end = SessionRun.Await(done, stream.Task, stops.Stop, Bounded, () => ++asked >= polls);

        Assert.Equal(SessionEnd.Abandoned, end);
        Assert.Equal(polls, asked);
        Assert.Equal(1, stops.Count);
        Assert.True(stream.Task.IsCompletedSuccessfully);
        Assert.False(done.WaitOne(0));
    }

    [Fact]
    public void ARunNeverAbandonedIsAskedUntilItsDeadline()
    {
        using var done = new ManualResetEvent(false);
        var stream = new TaskCompletionSource();
        var stops = new Stops(stream);
        var asked = 0;
        var deadline = TimeSpan.FromMilliseconds(350);

        var end = SessionRun.Await(done, stream.Task, stops.Stop, deadline, () => ++asked < 0);

        Assert.Equal(SessionEnd.DeadlinePassed, end);
        Assert.InRange(asked, 2, 5);
        Assert.Equal(1, stops.Count);
        Assert.True(stream.Task.IsCompletedSuccessfully);
    }

    // Linux CI, PR #718: with under a millisecond left the wait took no time at
    // all, so the run asked 1250 times instead of once more.
    [Theory]
    [InlineData(-50_000, 0)]
    [InlineData(0, 0)]
    [InlineData(1, 1)]
    [InlineData(4_000, 1)]
    [InlineData(9_999, 1)]
    [InlineData(10_000, 1)]
    [InlineData(10_001, 2)]
    [InlineData(499_999, 50)]
    [InlineData(999_999, 100)]
    [InlineData(1_000_000, 100)]
    [InlineData(1_000_001, 100)]
    [InlineData(50_000_000, 100)]
    public void AWaitNeverLastsNoTimeWhileAnyIsLeftNorLongerThanOnePoll(long leftTicks, int ms)
    {
        var slice = SessionRun.Slice(TimeSpan.FromTicks(leftTicks));

        Assert.Equal(TimeSpan.FromMilliseconds(ms), slice);
        Assert.Equal(0, slice.Ticks % TimeSpan.TicksPerMillisecond);
        Assert.Equal(leftTicks > 0, slice > TimeSpan.Zero);
        Assert.InRange(slice, TimeSpan.Zero, TimeSpan.FromMilliseconds(100));
    }

    [Fact]
    public void WhatTheWatcherSawOrAnEndedStreamOutranksAbandoning()
    {
        using var seen = new ManualResetEvent(true);
        using var unseen = new ManualResetEvent(false);
        var stream = new TaskCompletionSource();
        var stops = new Stops(stream);
        var asked = 0;

        var watched = SessionRun.Await(seen, stream.Task, stops.Stop, Bounded, () => ++asked > 0);
        var ended = SessionRun.Await(unseen, Task.CompletedTask, stops.Stop, Bounded, () =>
            ++asked > 0
        );

        Assert.Equal(SessionEnd.Watched, watched);
        Assert.Equal(SessionEnd.StreamEnded, ended);
        Assert.Equal(0, asked);
        Assert.Equal(1, stops.Count);
    }

    /// <summary>Counts stops; stopping ends <paramref name="stream"/> when given, as stopping a live session does.</summary>
    private sealed class Stops(TaskCompletionSource? stream = null)
    {
        public int Count { get; private set; }

        public void Stop()
        {
            Count++;
            _ = (stream?.TrySetResult());
        }
    }
}
