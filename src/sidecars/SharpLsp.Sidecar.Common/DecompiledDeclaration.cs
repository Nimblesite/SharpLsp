using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Serilog;

namespace SharpLsp.Sidecar.Common;

/// <summary>The syntax kind of a declaration looked up in decompiled C# source.</summary>
public enum DecompiledSymbolKind
{
    /// <summary>A class, struct, record, interface, enum, or delegate declaration.</summary>
    NamedType = 0,

    /// <summary>A method or constructor declaration.</summary>
    Method = 1,

    /// <summary>A property or indexer declaration.</summary>
    Property = 2,

    /// <summary>A field or enum-member declaration.</summary>
    Field = 3,

    /// <summary>An event or event-field declaration.</summary>
    Event = 4,
}

/// <summary>A parameter of a decompiled member: its C#-formatted type and declared name.</summary>
/// <param name="Type">The parameter type as written in C# source (for example, <c>string?</c> or <c>int</c>).</param>
/// <param name="Name">The parameter name as declared in metadata.</param>
public readonly record struct DecompiledParameter(string Type, string Name);

/// <summary>Language-neutral description of a metadata symbol to locate in decompiled C# source.</summary>
/// <param name="Kind">Declaration kind to match.</param>
/// <param name="Name">Declared name as written in C# source (constructors use the type name; indexers use <c>this</c>).</param>
/// <param name="Owner">Simple name of the immediately enclosing type, or <see langword="null"/> for a top-level type.</param>
/// <param name="Parameters">Ordered parameter list for overload selection.</param>
/// <param name="ContainingType">Enclosing type description to fall back to when the member itself is not written (e.g., an operator).</param>
public sealed record DecompiledSymbol(
    DecompiledSymbolKind Kind,
    string Name,
    string? Owner,
    IReadOnlyList<DecompiledParameter> Parameters,
    DecompiledSymbol? ContainingType = null
);

/// <summary>0-based line/column span of a declared symbol name in decompiled C# source.</summary>
/// <param name="StartLine">0-based start line.</param>
/// <param name="StartCharacter">0-based start column.</param>
/// <param name="EndLine">0-based end line.</param>
/// <param name="EndCharacter">0-based end column.</param>
public readonly record struct DecompiledSpan(
    int StartLine,
    int StartCharacter,
    int EndLine,
    int EndCharacter
);

/// <summary>
/// Finds where a metadata symbol is declared in its decompiled C# source through the
/// source's real Roslyn syntax tree: the name token of the declaration of the symbol's
/// own kind, name, enclosing type, and parameters. Shared by the C# and F# sidecars
/// ([DEFINITION-METADATA-DECLARATION], GitHub #391, #714).
/// </summary>
public static class DecompiledDeclaration
{
    private readonly record struct Declaration(
        SyntaxToken Name,
        DecompiledSymbolKind Kind,
        BaseParameterListSyntax? Parameters
    );

    /// <summary>
    /// Locate <paramref name="symbol"/>'s declared name in <paramref name="source"/>;
    /// falls back to its containing type when the member itself is not written there,
    /// and to the file origin when neither is present.
    /// </summary>
    public static DecompiledSpan Find(string source, DecompiledSymbol symbol)
    {
        ArgumentNullException.ThrowIfNull(source);
        ArgumentNullException.ThrowIfNull(symbol);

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
    /// Read <paramref name="filePath"/> and locate <paramref name="symbol"/>'s declared name,
    /// returning the file origin when the file cannot be read.
    /// </summary>
    public static DecompiledSpan FindInFile(string filePath, DecompiledSymbol symbol)
    {
        ArgumentNullException.ThrowIfNull(filePath);
        ArgumentNullException.ThrowIfNull(symbol);
        if (!File.Exists(filePath))
        {
            return default;
        }

        try
        {
            return Find(File.ReadAllText(filePath), symbol);
        }
        catch (IOException ex)
        {
            Log.Debug(ex, "[DecompiledDeclaration] Failed to read {File}", filePath);
            return default;
        }
    }

    private static DecompiledSpan? Best(List<Declaration> declarations, DecompiledSymbol symbol)
    {
        return declarations
            .Where(declared =>
                declared.Kind == symbol.Kind
                && string.Equals(declared.Name.ValueText, symbol.Name, StringComparison.Ordinal)
                && string.Equals(OwnerOf(declared.Name), symbol.Owner, StringComparison.Ordinal)
            )
            .OrderByDescending(declared => Likeness(declared.Parameters, symbol.Parameters))
            .Select(declared => (DecompiledSpan?)SpanOf(declared.Name))
            .FirstOrDefault();
    }

    private static DecompiledSpan SpanOf(SyntaxToken token)
    {
        var span = token.GetLocation().GetLineSpan().Span;
        return new(span.Start.Line, span.Start.Character, span.End.Line, span.End.Character);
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

    /// <summary>
    /// How alike a written parameter list and a symbol's are: 4 when every type agrees
    /// verbatim (including nullable annotations); 3 when base types and parameter names
    /// both agree (e.g. F# metadata <c>string</c> against decompiled <c>string?</c>);
    /// 2 when the names agree; 1 when only the count does; 0 otherwise.
    /// </summary>
    private static int Likeness(
        BaseParameterListSyntax? declared,
        IReadOnlyList<DecompiledParameter> parameters
    )
    {
        var written = declared?.Parameters ?? default;
        var exactTypes = written
            .Select(parameter => parameter.Type?.ToString())
            .SequenceEqual(parameters.Select(parameter => parameter.Type), StringComparer.Ordinal);
        if (exactTypes)
        {
            return 4;
        }

        var named = written
            .Select(parameter => parameter.Identifier.ValueText)
            .SequenceEqual(parameters.Select(parameter => parameter.Name), StringComparer.Ordinal);
        var baseTypes = written
            .Select(parameter => StripNullability(parameter.Type?.ToString()))
            .SequenceEqual(
                parameters.Select(parameter => StripNullability(parameter.Type)),
                StringComparer.Ordinal
            );
        return baseTypes && named ? 3
            : named ? 2
            : written.Count == parameters.Count ? 1
            : 0;
    }

    private static string? StripNullability(string? typeName)
    {
        return typeName?.Replace("?", string.Empty, StringComparison.Ordinal);
    }

    private static Declaration? Declared(SyntaxNode node)
    {
        return node switch
        {
            BaseTypeDeclarationSyntax type => Of(type.Identifier, DecompiledSymbolKind.NamedType),
            DelegateDeclarationSyntax type => Of(type.Identifier, DecompiledSymbolKind.NamedType),
            MethodDeclarationSyntax method => Of(
                method.Identifier,
                DecompiledSymbolKind.Method,
                method.ParameterList
            ),
            ConstructorDeclarationSyntax ctor => Of(
                ctor.Identifier,
                DecompiledSymbolKind.Method,
                ctor.ParameterList
            ),
            IndexerDeclarationSyntax item => Of(
                item.ThisKeyword,
                DecompiledSymbolKind.Property,
                item.ParameterList
            ),
            PropertyDeclarationSyntax property => Of(
                property.Identifier,
                DecompiledSymbolKind.Property
            ),
            EventDeclarationSyntax declared => Of(
                declared.Identifier,
                DecompiledSymbolKind.Event
            ),
            EnumMemberDeclarationSyntax member => Of(
                member.Identifier,
                DecompiledSymbolKind.Field
            ),
            VariableDeclaratorSyntax { Parent.Parent: BaseFieldDeclarationSyntax field } variable =>
                Of(
                    variable.Identifier,
                    field is EventFieldDeclarationSyntax
                        ? DecompiledSymbolKind.Event
                        : DecompiledSymbolKind.Field
                ),
            _ => null,
        };
    }

    private static Declaration Of(
        SyntaxToken name,
        DecompiledSymbolKind kind,
        BaseParameterListSyntax? parameters = null
    )
    {
        return new(name, kind, parameters);
    }
}
