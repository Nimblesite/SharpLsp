namespace SharpLsp.Sidecar.Common.Tests;

/// <summary>
/// [SHARPLSP-ARCHITECTURE-STATE]: a change is seen at once, announced to whoever watches,
/// and belongs to one root alone.
/// </summary>
public sealed class SignalTests
{
    [Fact]
    public void EveryChangeIsAnnouncedInOrderUntilTheWatcherLeaves()
    {
        var signal = new Signal<int>(1);
        var seen = new List<int>();
        using (signal.Subscribe(seen.Add))
        {
            Assert.Equal(1, signal.Value);
            Assert.Empty(seen);

            signal.Value = 2;
            Assert.Equal(4, signal.Update(value => value * 2));
            signal.Value = 4;
            Assert.Equal([2, 4, 4], seen);
        }

        signal.Value = 9;
        Assert.Equal(9, signal.Value);
        Assert.Equal([2, 4, 4], seen);
    }

    [Fact]
    public void ConcurrentChangesAreNeverLost()
    {
        const int changes = 10_000;
        var signal = new Signal<int>(0);
        var announced = 0;
        using var watching = signal.Subscribe(_ => Interlocked.Increment(ref announced));

        _ = Parallel.For(0, changes, _ => signal.Update(value => value + 1));

        Assert.Equal(changes, signal.Value);
        Assert.Equal(changes, announced);
    }

    [Fact]
    public void AnObserverMayReadAndChangeTheSignalItWatches()
    {
        var signal = new Signal<int>(0);
        using var watching = signal.Subscribe(value =>
        {
            if (value < 3)
            {
                signal.Value++;
            }
        });

        signal.Value = 1;

        Assert.Equal(3, signal.Value);
    }

    [Fact]
    public void TwoRootsShareNothing()
    {
        var first = new SidecarState();
        var second = new SidecarState();
        var heard = new List<string?>();
        using var watching = second.Progress.Subscribe(step => heard.Add(step?.project));

        first.Report("loaded", "/w/First.csproj", 1, 2);
        _ = first.Restores.Update(restores => restores.SetItem("/w/First.csproj", 1));

        Assert.Equal(
            ("loaded", 1, 2),
            (first.Progress.Value?.phase, first.Progress.Value?.done, first.Progress.Value?.total)
        );
        Assert.Null(second.Progress.Value);
        Assert.Empty(heard);
        Assert.Empty(second.Restores.Value);
        Assert.NotSame(first.Paths, second.Paths);
    }
}
