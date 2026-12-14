using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Text;
using static Microsoft.CodeAnalysis.SymbolKind;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>
/// Finds where a metadata symbol is declared in its decompiled source, through the
/// source's syntax tree: the name token of the declaration of the symbol's own kind,
/// name and parameters. A text search lands on the first overload, or on a call to
/// the member from an earlier member's body.
/// Implements [DEFINITION-METADATA-DECLARATION].
/// </summary>
internal static class DecompiledDeclaration
{
    /// <summary>A declaration in decompiled source: its name token, kind and parameters.</summary>
    private readonly record struct Declaration(
        SyntaxToken Name,
        SymbolKind Kind,
        BaseParameterListSyntax? Parameters
    );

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
        List<Declaration> declarations =
        [
            .. CSharpSyntaxTree
                .ParseText(source)
                .GetRoot()
                .DescendantNodes()
                .Select(Declared)
                .OfType<Declaration>(),
        ];
        return Best(declarations, symbol)
            ?? (symbol.ContainingType is { } type ? Best(declarations, type) : null)
            ?? default;
    }

    /// <summary>
    /// The declaration of <paramref name="symbol"/>'s kind and name, in the type that holds
    /// it, whose parameters are most like its own.
    /// </summary>
    private static LinePositionSpan? Best(List<Declaration> declarations, ISymbol symbol)
    {
        var name = DeclaredName(symbol);
        var owner = symbol.ContainingType?.Name;
        return declarations
            .Where(declared =>
                declared.Kind == symbol.Kind
                && string.Equals(declared.Name.ValueText, name, StringComparison.Ordinal)
                && string.Equals(OwnerOf(declared.Name), owner, StringComparison.Ordinal)
            )
            .OrderByDescending(declared => Likeness(declared.Parameters, ParametersOf(symbol)))
            .Select(declared => (LinePositionSpan?)declared.Name.GetLocation().GetLineSpan().Span)
            .FirstOrDefault();
    }

    /// <summary>
    /// The name <paramref name="symbol"/> is declared under in source: a constructor is
    /// written as its type's name and an indexer as <c>this</c>, never as the metadata's
    /// <c>.ctor</c> or <c>Item</c>.
    /// </summary>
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

    /// <summary>The name of the type a declaration is written in; null for a top-level type.</summary>
    private static string? OwnerOf(SyntaxToken name)
    {
        return name
            .Parent?.Ancestors()
            .OfType<BaseTypeDeclarationSyntax>()
            .FirstOrDefault()
            ?.Identifier.ValueText;
    }

    private static ImmutableArray<IParameterSymbol> ParametersOf(ISymbol symbol)
    {
        return symbol switch
        {
            IMethodSymbol method => method.Parameters,
            IPropertySymbol property => property.Parameters,
            _ => [],
        };
    }

    /// <summary>
    /// How alike a written parameter list and a symbol's are: 3 when every type agrees,
    /// which is the overload itself; 2 when the names do; 1 when only the count does.
    /// </summary>
    private static int Likeness(
        BaseParameterListSyntax? declared,
        ImmutableArray<IParameterSymbol> parameters
    )
    {
        var written = declared?.Parameters ?? default;
        var typed = written
            .Select(parameter => parameter.Type?.ToString())
            .SequenceEqual(
                parameters.Select(parameter => parameter.Type.ToDisplayString(AsWritten))
            );
        var named = written
            .Select(parameter => parameter.Identifier.ValueText)
            .SequenceEqual(parameters.Select(parameter => parameter.Name));
        return typed ? 3
            : named ? 2
            : written.Count == parameters.Length ? 1
            : 0;
    }

    private static Declaration? Declared(SyntaxNode node)
    {
        return node switch
        {
            BaseTypeDeclarationSyntax type => Of(type.Identifier, NamedType),
            DelegateDeclarationSyntax type => Of(type.Identifier, NamedType),
            MethodDeclarationSyntax method => Of(method.Identifier, Method, method.ParameterList),
            ConstructorDeclarationSyntax type => Of(type.Identifier, Method, type.ParameterList),
            IndexerDeclarationSyntax item => Of(item.ThisKeyword, Property, item.ParameterList),
            PropertyDeclarationSyntax property => Of(property.Identifier, Property),
            EventDeclarationSyntax declared => Of(declared.Identifier, Event),
            EnumMemberDeclarationSyntax member => Of(member.Identifier, Field),
            VariableDeclaratorSyntax { Parent.Parent: BaseFieldDeclarationSyntax field } variable =>
                Of(variable.Identifier, field is EventFieldDeclarationSyntax ? Event : Field),
            _ => null,
        };
    }

    private static Declaration Of(
        SyntaxToken name,
        SymbolKind kind,
        BaseParameterListSyntax? parameters = null
    )
    {
        return new(name, kind, parameters);
    }
}
