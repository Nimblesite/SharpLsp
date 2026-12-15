using Xunit;

namespace SharpLsp.Profiler.Engine.Tests;

/// <summary>Tests [PROFILER-SHARED-LIBRARY-ENGINE-WEIGHT]: every tick stands for the time since the one before it.</summary>
public sealed class TickWeightTests
{
    [Theory]
    [InlineData(100.0, 101.0, 1.0)]
    [InlineData(100.0, 104.5, 4.5)]
    [InlineData(100.0, 115.625, 15.625)]
    [InlineData(100.0, 150.0, 50.0)]
    public void ALateTickCoversTheTimeItMissed(double previous, double at, double expected)
    {
        Assert.Equal(expected, Symbolizer.TickWeight(previous, at), 9);
    }

    [Theory]
    [InlineData(double.NaN, 5.0)]
    [InlineData(5.0, double.NaN)]
    [InlineData(5.0, 5.0)]
    [InlineData(5.0, 4.0)]
    public void ATickWithNoTickBeforeItCountsAsOneInterval(double previous, double at)
    {
        Assert.Equal(1.0, Symbolizer.TickWeight(previous, at), 9);
    }

    [Theory]
    [InlineData(250.0)]
    [InlineData(60_000.0)]
    public void ASuspendedProcessDoesNotCreditItsSleepToOneStack(double gap)
    {
        Assert.Equal(100.0, Symbolizer.TickWeight(1.0, 1.0 + gap), 9);
    }

    [Fact]
    public void EqualStagesWeighTheSameAtAnySamplingRate()
    {
        double Stage(double gap)
        {
            return Enumerable
                .Range(1, (int)(3000 / gap))
                .Sum(tick => Symbolizer.TickWeight((tick - 1) * gap, tick * gap));
        }

        Assert.Equal(Stage(2.0), Stage(6.0), 6);
        Assert.Equal(Stage(2.0), Stage(15.625), 6);
        Assert.Equal(3000.0, Stage(2.0), 6);
    }
}
