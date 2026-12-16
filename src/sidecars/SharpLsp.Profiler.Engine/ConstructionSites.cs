// Where an assembly's own code constructs its types. Implements [PROF-DOTNET-SOURCE].
//
// Every member F# generates for a record or a union carries only hidden
// sequence points, so such a type has no declaration to anchor at. The code
// that builds it does: a `newobj` of one of its constructors, or for a union
// case the static `New<Case>` factory F# emits on the union. Only code with
// visible sequence points counts, which leaves out the generated factories.
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;

namespace SharpLsp.Profiler.Engine;

internal static class ConstructionSites
{
    /// <summary>Each constructed type's lowest construction site that `locate` places, over every method body.</summary>
    public static Dictionary<TypeDefinitionHandle, (string File, int Line)> Index(
        PEReader pe,
        MetadataReader metadata,
        MetadataReader pdb,
        Func<SequencePoint, (string File, int Line)?> locate
    )
    {
        var sites = new Dictionary<TypeDefinitionHandle, (string File, int Line)>();
        foreach (
            var (type, point) in metadata.MethodDefinitions.SelectMany(method =>
                InMethod(pe, metadata, pdb, method)
            )
        )
        {
            if (
                locate(point) is { } site
                && (!sites.TryGetValue(type, out var known) || site.Line < known.Line)
            )
            {
                sites[type] = site;
            }
        }
        return sites;
    }

    private static List<(TypeDefinitionHandle Type, SequencePoint Point)> InMethod(
        PEReader pe,
        MetadataReader metadata,
        MetadataReader pdb,
        MethodDefinitionHandle method
    )
    {
        var points = pdb.GetMethodDebugInformation(method.ToDebugInformationHandle())
            .GetSequencePoints()
            .Where(point => !point.IsHidden)
            .OrderBy(point => point.Offset)
            .ToList();
        var rva = metadata.GetMethodDefinition(method).RelativeVirtualAddress;
        return points.Count == 0 || rva == 0
            ? []
            :
            [
                .. Constructions(metadata, pe.GetMethodBody(rva).GetILReader())
                    .Select(found =>
                        (
                            found.Type,
                            Point: points.LastOrDefault(point => point.Offset <= found.Offset)
                        )
                    )
                    .Where(found => found.Point.Document is { IsNil: false }),
            ];
    }

    internal static List<(TypeDefinitionHandle Type, int Offset)> Constructions(
        MetadataReader metadata,
        BlobReader il
    )
    {
        var found = new List<(TypeDefinitionHandle, int)>();
        while (il.RemainingBytes > 0)
        {
            var offset = il.Offset;
            var code = ReadOpCode(ref il);
            if (code is ILOpCode.Newobj or ILOpCode.Call)
            {
                var constructed = Constructed(
                    metadata,
                    code,
                    MetadataTokens.EntityHandle(il.ReadInt32())
                );
                if (constructed is { } type)
                {
                    found.Add((type, offset));
                }
                continue;
            }
            Skip(ref il, code);
        }
        return found;
    }

    private static ILOpCode ReadOpCode(ref BlobReader il)
    {
        var first = il.ReadByte();
        return (ILOpCode)(first == 0xFE ? 0xFE00 | il.ReadByte() : first);
    }

    /// <summary>Step over an operand. Reading a switch's count moves the offset its targets start at.</summary>
    private static void Skip(ref BlobReader il, ILOpCode code)
    {
        var width = code == ILOpCode.Switch ? 4 * il.ReadInt32() : OperandSize(code);
        il.Offset += width;
    }

    private static int OperandSize(ILOpCode code)
    {
        return code.IsBranch() ? code.GetBranchOperandSize() : PlainOperandSize(code);
    }

    /// <summary>The operand width ECMA-335 III gives each instruction that neither branches nor switches.</summary>
    private static int PlainOperandSize(ILOpCode code)
    {
        return TakesByte(code) ? 1
            : TakesVariableNumber(code) ? 2
            : code is ILOpCode.Ldc_i8 or ILOpCode.Ldc_r8 ? 8
            : code is ILOpCode.Ldc_i4 or ILOpCode.Ldc_r4 || TakesToken(code) ? 4
            : 0;
    }

    private static bool TakesByte(ILOpCode code)
    {
        return code
            is (>= ILOpCode.Ldarg_s and <= ILOpCode.Stloc_s)
                or ILOpCode.Ldc_i4_s
                or ILOpCode.Unaligned;
    }

    private static bool TakesVariableNumber(ILOpCode code)
    {
        return code is >= ILOpCode.Ldarg and <= ILOpCode.Stloc;
    }

    private static bool TakesToken(ILOpCode code)
    {
        return code
            is ILOpCode.Jmp
                or ILOpCode.Call
                or ILOpCode.Calli
                or (>= ILOpCode.Callvirt and <= ILOpCode.Isinst)
                or ILOpCode.Unbox
                or (>= ILOpCode.Ldfld and <= ILOpCode.Stobj)
                or ILOpCode.Box
                or ILOpCode.Newarr
                or ILOpCode.Ldelema
                or (>= ILOpCode.Ldelem and <= ILOpCode.Unbox_any)
                or ILOpCode.Refanyval
                or ILOpCode.Mkrefany
                or ILOpCode.Ldtoken
                or ILOpCode.Ldftn
                or ILOpCode.Ldvirtftn
                or ILOpCode.Initobj
                or ILOpCode.Constrained
                or ILOpCode.Sizeof;
    }

    /// <summary>The type a `newobj` or a `New&lt;Case&gt;` call builds, when this module defines it.</summary>
    private static TypeDefinitionHandle? Constructed(
        MetadataReader metadata,
        ILOpCode code,
        EntityHandle target
    )
    {
        return Callee(metadata, target) is not { } callee ? null
            : code == ILOpCode.Newobj ? callee.Type
            : callee.Name.StartsWith("New", StringComparison.Ordinal)
                ? CaseOf(metadata, callee.Type, callee.Name[3..])
            : null;
    }

    /// <summary>A multi-case union builds the nested `Case` class; a single-case union builds itself.</summary>
    private static TypeDefinitionHandle CaseOf(
        MetadataReader metadata,
        TypeDefinitionHandle union,
        string caseName
    )
    {
        return metadata
            .GetTypeDefinition(union)
            .GetNestedTypes()
            .Where(nested =>
                metadata.StringComparer.Equals(metadata.GetTypeDefinition(nested).Name, caseName)
            )
            .Select(nested => (TypeDefinitionHandle?)nested)
            .FirstOrDefault()
            ?? union;
    }

    /// <summary>A called method's declaring type and name; a generic type's members arrive as member references.</summary>
    private static (TypeDefinitionHandle Type, string Name)? Callee(
        MetadataReader metadata,
        EntityHandle target
    )
    {
        return target.Kind == HandleKind.MethodDefinition
                ? Defined(metadata, metadata.GetMethodDefinition((MethodDefinitionHandle)target))
            : target.Kind == HandleKind.MemberReference
                ? Referenced(metadata, metadata.GetMemberReference((MemberReferenceHandle)target))
            : null;
    }

    private static (TypeDefinitionHandle Type, string Name) Defined(
        MetadataReader metadata,
        MethodDefinition method
    )
    {
        return (method.GetDeclaringType(), metadata.GetString(method.Name));
    }

    private static (TypeDefinitionHandle Type, string Name)? Referenced(
        MetadataReader metadata,
        MemberReference member
    )
    {
        return
            member.Parent.Kind == HandleKind.TypeSpecification
            && Instantiated(metadata, (TypeSpecificationHandle)member.Parent) is { } type
            ? (type, metadata.GetString(member.Name))
            : null;
    }

    /// <summary>The definition a `Generic&lt;Args&gt;` instantiation closes, when this module defines it.</summary>
    private static TypeDefinitionHandle? Instantiated(
        MetadataReader metadata,
        TypeSpecificationHandle spec
    )
    {
        var signature = metadata.GetBlobReader(metadata.GetTypeSpecification(spec).Signature);
        // Reads in signature order, each only after the one before it matched.
        return
            IsGenericInstance(ref signature)
            && signature.ReadSignatureTypeCode() is SignatureTypeCode.TypeHandle
            && signature.ReadTypeHandle() is { Kind: HandleKind.TypeDefinition } definition
            ? (TypeDefinitionHandle)definition
            : null;
    }

    private static bool IsGenericInstance(ref BlobReader signature)
    {
        return signature.ReadSignatureTypeCode() is SignatureTypeCode.GenericTypeInstance;
    }
}
