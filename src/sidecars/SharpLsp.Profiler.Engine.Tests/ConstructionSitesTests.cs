// Finding what a method body constructs. Tests [PROF-DOTNET-SOURCE].
using System.Collections.Immutable;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using Xunit;

namespace SharpLsp.Profiler.Engine.Tests;

public sealed class ConstructionSitesTests
{
    private const byte Newobj = 0x73;

    /// <summary>The module's second type and its only method: the constructor the IL below calls.</summary>
    private static readonly TypeDefinitionHandle Built = MetadataTokens.TypeDefinitionHandle(2);
    private static readonly byte[] Construct =
    [
        Newobj,
        .. Token(MetadataTokens.MethodDefinitionHandle(1)),
    ];

    /// <summary>
    /// Every instruction is stepped over by its exact width. The operand bytes are opcodes
    /// themselves, so a scan that loses its place reads them and misses the construction.
    /// </summary>
    [Theory]
    [InlineData("nop", new byte[] { 0x00 })]
    [InlineData("ldarg.s", new byte[] { 0x0E, 0x20 })]
    [InlineData("ldarg", new byte[] { 0xFE, 0x09, 0x20, 0x20 })]
    [InlineData("ldc.i4.s", new byte[] { 0x1F, 0x20 })]
    [InlineData("ldc.i4", new byte[] { 0x20, 0x20, 0x20, 0x20, 0x20 })]
    [InlineData("ldc.r8", new byte[] { 0x23, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20 })]
    [InlineData("br.s", new byte[] { 0x2B, 0x20 })]
    [InlineData("br", new byte[] { 0x38, 0x20, 0x20, 0x20, 0x20 })]
    [InlineData("ldfld", new byte[] { 0x7B, 0x20, 0x20, 0x20, 0x20 })]
    [InlineData("unaligned.", new byte[] { 0xFE, 0x12, 0x20 })]
    [InlineData("switch of none", new byte[] { 0x45, 0, 0, 0, 0 })]
    [InlineData("switch of one", new byte[] { 0x45, 1, 0, 0, 0, 0x20, 0x20, 0x20, 0x20 })]
    [InlineData(
        "switch of two",
        new byte[] { 0x45, 2, 0, 0, 0, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20 }
    )]
    public void A_construction_is_found_at_its_own_offset_after_any_instruction(
        string instruction,
        byte[] before
    )
    {
        var found = Constructions([.. before, .. Construct, .. before, .. Construct]);

        Assert.True(found.Count == 2, $"{instruction}: found {found.Count} of 2 constructions");
        Assert.All(found, site => Assert.Equal(Built, site.Type));
        Assert.Equal(before.Length, found[0].Offset);
        Assert.Equal((2 * before.Length) + Construct.Length, found[1].Offset);
        Assert.Empty(Constructions(before));
    }

    private static List<(TypeDefinitionHandle Type, int Offset)> Constructions(byte[] il)
    {
        var builder = new MetadataBuilder();
        var body = builder.GetOrAddBlob(il);
        using var module = MetadataReaderProvider.FromMetadataImage(Module(builder));
        var metadata = module.GetMetadataReader();
        return ConstructionSites.Constructions(metadata, metadata.GetBlobReader(body));
    }

    private static ImmutableArray<byte> Module(MetadataBuilder builder)
    {
        _ = builder.AddModule(0, default, default, default, default);
        var (fields, methods) = (
            MetadataTokens.FieldDefinitionHandle(1),
            MetadataTokens.MethodDefinitionHandle(1)
        );
        _ = builder.AddTypeDefinition(
            default,
            default,
            builder.GetOrAddString("<Module>"),
            default,
            fields,
            methods
        );
        _ = builder.AddTypeDefinition(
            TypeAttributes.Public,
            default,
            builder.GetOrAddString("Order"),
            default,
            fields,
            methods
        );
        _ = builder.AddMethodDefinition(
            MethodAttributes.Public,
            MethodImplAttributes.IL,
            builder.GetOrAddString(".ctor"),
            builder.GetOrAddBlob(new byte[] { 0x20, 0x00, 0x01 }),
            -1,
            MetadataTokens.ParameterHandle(1)
        );
        var image = new BlobBuilder();
        new MetadataRootBuilder(builder).Serialize(image, 0, 0);
        return image.ToImmutableArray();
    }

    private static byte[] Token(EntityHandle handle)
    {
        return BitConverter.GetBytes(MetadataTokens.GetToken(handle));
    }
}
