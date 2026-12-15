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
        var assembly = System.Reflection.Assembly.Load(name);

        Assert.Equal(string.Empty, string.Join('\n', NoStaticState.In(assembly)));
    }
}
