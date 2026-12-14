using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Text;
using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// [DEFINITION-METADATA-DECLARATION]: a metadata symbol lands on its own declaration
/// in decompiled source. The symbols are real ones, read from the assemblies this
/// process runs on, and the first test decompiles those assemblies for real.
/// </summary>
public sealed class DecompiledDeclarationTests
{
    private static readonly CSharpCompilation Runtime = CSharpCompilation.Create(
        "Probe",
        references: NativePaths
            .SearchPathEntries((string?)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES"))
            .Select(assembly => MetadataReference.CreateFromFile(assembly))
    );

    private static ISymbol SymbolOf(string id)
    {
        var symbol = DocumentationCommentId.GetFirstSymbolForDeclarationId(id, Runtime);
        Assert.NotNull(symbol);
        return symbol;
    }

    [Theory]
    // An overload is told from its siblings by its parameters' types.
    [InlineData("M:System.Text.StringBuilder.Append(System.Char)", "Append", "Append(char value)")]
    [InlineData(
        "M:System.String.Concat(System.String,System.String,System.String)",
        "Concat",
        "Concat(string? str0, string? str1, string? str2)"
    )]
    [InlineData(
        "M:System.Text.StringBuilder.#ctor(System.Int32,System.Int32)",
        "StringBuilder",
        "StringBuilder(int capacity, int maxCapacity)"
    )]
    // Members written with no parameter list of their own.
    [InlineData("F:System.String.Empty", "Empty", "static readonly string Empty")]
    [InlineData("F:System.DayOfWeek.Monday", "Monday", "Monday")]
    [InlineData("E:System.Console.CancelKeyPress", "CancelKeyPress", "event ")]
    [InlineData(
        "P:System.Collections.Generic.List`1.Item(System.Int32)",
        "this",
        "T this[int index]"
    )]
    // A nested type and its member, inside the outermost type's source.
    [InlineData(
        "T:System.Collections.Generic.List`1.Enumerator",
        "Enumerator",
        "struct Enumerator"
    )]
    [InlineData("P:System.Collections.Generic.List`1.Enumerator.Current", "Current", "T Current")]
    // An operator has no name to land on, so its type's is used.
    [InlineData(
        "M:System.TimeSpan.op_Addition(System.TimeSpan,System.TimeSpan)",
        "TimeSpan",
        "struct TimeSpan"
    )]
    public void A_runtime_symbol_lands_on_its_own_declaration(
        string id,
        string name,
        string written
    )
    {
        var location = MetadataNavigator.ResolveMetadataSymbol(SymbolOf(id), Runtime);

        Assert.NotNull(location);
        var line = File.ReadLines(location.FilePath).ElementAt(location.Line);
        Assert.Equal(name, line[location.Character..location.EndCharacter]);
        Assert.Contains(written, line, StringComparison.Ordinal);
        Assert.Equal(location.Line, location.EndLine);
        Assert.True(location.Line > 0, $"{id} is declared on line {location.Line}");
    }

    [Fact]
    public void The_nearest_overload_wins_and_a_call_is_never_a_declaration()
    {
        var writeLine = SymbolOf("M:System.Console.WriteLine(System.String)");
        const string Exact = "    void WriteLine(string? value) { }\n";
        const string Named = "    void WriteLine(int value) { }\n";
        const string Counted = "    void WriteLine(string text) { }\n";
        const string Calling = "    void WriteLine() { Other. WriteLine(1); }\n";
        const string Longer = "    void WriteLine(string value, int extra) { }\n";

        // Types and names, then names, then the count, then the first one written.
        Assert.Equal(4, LineOf(Calling + Longer + Counted + Named + Exact, writeLine));
        Assert.Equal(3, LineOf(Calling + Longer + Counted + Named, writeLine));
        Assert.Equal(2, LineOf(Calling + Longer + Counted, writeLine));
        Assert.Equal(0, LineOf(Calling + Longer, writeLine));
        Assert.Equal(new LinePosition(1, 9), Find(Calling, writeLine).Start);
        Assert.Equal(new LinePosition(1, 18), Find(Calling, writeLine).End);

        // A nested type's member of the same name is not this type's.
        const string Nested = "    class Inner { void WriteLine(string? value) { } }\n";
        Assert.Equal(1, LineOf(Nested + Calling, writeLine));
        Assert.Equal(new LinePosition(0, 6), Find(Nested, writeLine).Start);

        // No method of the name: a field called the same is another kind of thing,
        // so the type's own name is where the symbol lives.
        var field = Find("    int WriteLine;\n", writeLine);
        Assert.Equal(new LinePosition(0, 6), field.Start);
        Assert.Equal(new LinePosition(0, 13), field.End);

        // Neither the member nor its type is written here: the start of the file.
        var absent = DecompiledDeclaration.Find("class Other { void WriteLine() { } }", writeLine);
        Assert.Equal(default, absent);
        Assert.Equal(default, DecompiledDeclaration.Find(string.Empty, writeLine));
    }

    /// <summary>Where <paramref name="symbol"/> lands in a <c>Console</c> class holding <paramref name="members"/>.</summary>
    private static LinePositionSpan Find(string members, ISymbol symbol)
    {
        return DecompiledDeclaration.Find($"class Console {{\n{members}}}\n", symbol);
    }

    /// <summary>The 0-based member <paramref name="symbol"/> lands on, of the <paramref name="members"/> written one per line.</summary>
    private static int LineOf(string members, ISymbol symbol)
    {
        return Find(members, symbol).Start.Line - 1;
    }
}
