using System.Collections.Immutable;
using System.Reflection;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>No shipped assembly holds state in a static. [SHARPLSP-ARCHITECTURE-STATE]</summary>
public sealed class NoStaticStateTests
{
    [Theory]
    [InlineData("SharpLsp.Sidecar.Common")]
    [InlineData("SharpLsp.Sidecar.CSharp")]
    [InlineData("SharpLsp.Sidecar.FSharp")]
    [InlineData("lsp-profiler-dotnet-engine")]
    public void AShippedAssemblyHoldsNoStateInAStatic(string name)
    {
        Assert.Empty(NoStaticState.In(Assembly.Load(name)));
    }

    /// <summary>
    /// The gate only means something if it can fail: each way to share state through a static
    /// is named, and each constant beside it is not.
    /// </summary>
    [Fact]
    public void EveryWayToShareStateIsRefusedAndEveryConstantAllowed()
    {
        var refused = NoStaticState.In(typeof(NoStaticStateTests).Assembly);

        string[] shared =
        [
            nameof(Shared.Counter),
            nameof(Shared.Names),
            nameof(Shared.Table),
            nameof(Shared.Cell),
            nameof(Shared.Flow),
            nameof(Shared.PerThread),
            nameof(Shared.Gate),
            nameof(Shared.Deferred),
            nameof(Shared.Buried),
        ];
        Assert.All(shared, name =>
            Assert.Contains(refused, found => Names(found, nameof(Shared), name))
        );
        Assert.Contains(refused, found =>
            found.EndsWith($".{nameof(Shared.Counter)} can be reassigned", StringComparison.Ordinal)
        );
        Assert.Equal(
            shared.Length,
            refused.Count(found => found.Contains($"+{nameof(Shared)}.", StringComparison.Ordinal))
        );
        Assert.DoesNotContain(refused, found =>
            found.Contains($"+{nameof(Constant)}.", StringComparison.Ordinal)
        );
    }

    private static bool Names(string found, string holder, string member)
    {
        return found.Contains($"+{holder}.{member}", StringComparison.Ordinal);
    }

    private sealed record Box(int[] Cells);

    private sealed record Pair(string Name, int Count);

    private static class Shared
    {
        public static int Counter = 1;
        public static readonly int[] Names = [1];
        public static readonly Dictionary<string, int> Table = [];
        public static readonly Signal<int> Cell = new(0);
        public static readonly AsyncLocal<int> Flow = new();
        public static readonly ThreadLocal<int> PerThread = new();
        public static readonly object Gate = new();
        public static readonly Lazy<int> Deferred = new(() => Counter);
        public static readonly ImmutableArray<Box> Buried = [new([1])];
    }

    private static class Constant
    {
        public const int Limit = 3;
        public static readonly TimeSpan Wait = TimeSpan.FromSeconds(Limit);
        public static readonly string Text = Wait.ToString();
        public static readonly ImmutableArray<Pair> Pairs = [new(Text, Limit)];
    }
}
