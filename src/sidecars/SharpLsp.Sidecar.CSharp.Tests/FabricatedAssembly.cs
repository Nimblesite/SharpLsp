using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// Assemblies a fixture writes itself with the real compiler, where no SDK on the machine
/// ships the one it needs: a generator built against a Roslyn newer than any running.
/// </summary>
internal static class FabricatedAssembly
{
    /// <summary>A version above every compiler the sidecar can host.</summary>
    public const string NewerVersion = "99.0.0.0";

    /// <summary>
    /// A <c>Microsoft.CodeAnalysis</c> newer than any running, declaring only what marks a
    /// type as a source generator or as an analyzer.
    /// </summary>
    public static CSharpCompilation NewerRoslyn()
    {
        return Compile(
            "Microsoft.CodeAnalysis",
            $$"""
            [assembly: System.Reflection.AssemblyVersion("{{NewerVersion}}")]

            namespace Microsoft.CodeAnalysis
            {
                public sealed class GeneratorAttribute : System.Attribute { }
            }

            namespace Microsoft.CodeAnalysis.Diagnostics
            {
                public sealed class DiagnosticAnalyzerAttribute : System.Attribute
                {
                    public DiagnosticAnalyzerAttribute(string first, params string[] others) { }
                }
            }
            """,
            []
        );
    }

    /// <summary>Compile <paramref name="source"/> as the library <paramref name="name"/>.</summary>
    public static CSharpCompilation Compile(
        string name,
        string source,
        IEnumerable<MetadataReference> references
    )
    {
        return CSharpCompilation.Create(
            name,
            [CSharpSyntaxTree.ParseText(source)],
            [.. Basic.Reference.Assemblies.Net100.References.All, .. references],
            new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary)
        );
    }

    /// <summary>The compiled image, which must compile cleanly.</summary>
    public static byte[] Emit(CSharpCompilation compilation)
    {
        using var image = new MemoryStream();
        var emitted = compilation.Emit(image);
        Assert.True(emitted.Success, string.Join('\n', emitted.Diagnostics));
        return image.ToArray();
    }
}
