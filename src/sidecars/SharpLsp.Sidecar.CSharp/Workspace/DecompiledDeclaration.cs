using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Text;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Adapts Roslyn <see cref="ISymbol"/> metadata into the shared syntax-tree-based
/// <see cref="Common.DecompiledDeclaration"/> lookup.
/// Implements [DEFINITION-METADATA-DECLARATION].
/// </summary>
internal static class DecompiledDeclaration
{
    private static readonly SymbolDisplayFormat AsWritten =
        SymbolDisplayFormat.MinimallyQualifiedFormat.AddMiscellaneousOptions(
            SymbolDisplayMiscellaneousOptions.IncludeNullableReferenceTypeModifier
        );

    /// <summary>
    /// The span of <paramref name="symbol"/>'s declared name in <paramref name="source"/>;
    /// its containing type's when the member itself is not written there (an operator, an
    /// accessor), and the start of the file when neither is.
    /// </summary>
    public static LinePositionSpan Find(string source, ISymbol symbol)
    {
        var span = Common.DecompiledDeclaration.Find(source, Describe(symbol));
        return new(
            new LinePosition(span.StartLine, span.StartCharacter),
            new LinePosition(span.EndLine, span.EndCharacter)
        );
    }

    private static DecompiledSymbol Describe(ISymbol symbol)
    {
        var containingType = symbol.ContainingType is { } owner ? Describe(owner) : null;
        return new(
            KindOf(symbol),
            DeclaredName(symbol),
            symbol.ContainingType?.Name,
            ParametersOf(symbol),
            containingType
        );
    }

    private static DecompiledSymbolKind KindOf(ISymbol symbol)
    {
        return symbol switch
        {
            INamedTypeSymbol => DecompiledSymbolKind.NamedType,
            IMethodSymbol => DecompiledSymbolKind.Method,
            IPropertySymbol => DecompiledSymbolKind.Property,
            IFieldSymbol => DecompiledSymbolKind.Field,
            IEventSymbol => DecompiledSymbolKind.Event,
            _ => DecompiledSymbolKind.Method,
        };
    }

    private static string DeclaredName(ISymbol symbol)
    {
        return symbol switch
        {
            IMethodSymbol { MethodKind: MethodKind.Constructor or MethodKind.StaticConstructor } =>
                symbol.ContainingType.Name,
            IPropertySymbol { IsIndexer: true } => "this",
            _ => symbol.Name,
        };
    }

    private static DecompiledParameter[] ParametersOf(ISymbol symbol)
    {
        var parameters = symbol switch
        {
            IMethodSymbol method => method.Parameters,
            IPropertySymbol property => property.Parameters,
            _ => [],
        };
        return
        [
            .. parameters.Select(parameter => new DecompiledParameter(
                parameter.Type.ToDisplayString(AsWritten),
                parameter.Name
            )),
        ];
    }
}
