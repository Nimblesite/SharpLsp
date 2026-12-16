using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Text;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Razor;

/// <summary>One C# fragment: the same text at a Razor offset and at a generated offset.</summary>
internal readonly record struct RazorMapping(int RazorStart, int GeneratedStart, int Length)
{
    public int RazorEnd => RazorStart + Length;

    public int GeneratedEnd => GeneratedStart + Length;
}

/// <summary>
/// The verified map between a Razor file and its C# projection, built from the projection's
/// <c>#line</c> mappings. Every entry pairs two spans that hold the same text, measured by
/// comparing that text, because Roslyn reports a mapped span's end one character past the
/// fragment. Implements [RAZOR-ARCHITECTURE-PROJECTION].
/// </summary>
internal sealed class RazorSpanMap(ImmutableArray<RazorMapping> mappings)
{
    public ImmutableArray<RazorMapping> Mappings => mappings;

    /// <summary>Build the map from the <paramref name="tree"/>'s mappings into <paramref name="razorPath"/>.</summary>
    public static RazorSpanMap Build(
        SyntaxTree tree,
        SourceText generated,
        SourceText razor,
        string razorPath
    )
    {
        var paths = NativePaths.Comparer;
        return new([
            .. tree.GetLineMappings()
                .Where(mapping => Targets(paths, mapping, razorPath))
                .SelectMany(mapping => MeasureAll(mapping, generated, razor))
                .OrderBy(mapping => mapping.RazorStart),
        ]);
    }

    /// <summary>
    /// The generated offset of a Razor offset that some entry contains or ends at; the
    /// containing entry wins, so a caret just after <c>@curr</c> still maps.
    /// </summary>
    public int? ToGenerated(int razorOffset)
    {
        var containing = mappings.FirstOrDefault(entry =>
            entry.RazorStart <= razorOffset && razorOffset < entry.RazorEnd
        );
        var entry = containing.Length > 0 ? containing : EndingAt(razorOffset);
        return entry is { } found ? found.GeneratedStart + (razorOffset - found.RazorStart) : null;
    }

    /// <summary>The Razor span of a generated span that lies entirely inside one entry.</summary>
    public TextSpan? ToRazor(TextSpan generated)
    {
        foreach (var entry in mappings)
        {
            if (entry.GeneratedStart <= generated.Start && generated.End <= entry.GeneratedEnd)
            {
                return new TextSpan(
                    entry.RazorStart + (generated.Start - entry.GeneratedStart),
                    generated.Length
                );
            }
        }

        return null;
    }

    /// <summary>
    /// This map, built on a copy of the Razor file that <paramref name="insertions"/> made,
    /// read in the file itself. An entry keeps only its part before the first insertion it holds:
    /// C# the copy finished inside a fragment has nothing in the file to map to, and a part
    /// after it would start at the caret and claim it. Each part then moves back past the
    /// insertions before it. [RAZOR-FEATURES-COMPLETION]
    /// </summary>
    public RazorSpanMap Without(ImmutableArray<TextChange> insertions)
    {
        var inserted = InCopy(insertions);
        return new([
            .. mappings
                .SelectMany(entry => Before(entry, inserted))
                .Select(part =>
                    part with
                    {
                        RazorStart =
                            part.RazorStart
                            - inserted
                                .Where(span => span.End <= part.RazorStart)
                                .Sum(span => span.Length),
                    }
                ),
        ]);
    }

    /// <summary>The part of <paramref name="entry"/> before the first span of <paramref name="inserted"/> it holds.</summary>
    private static IEnumerable<RazorMapping> Before(
        RazorMapping entry,
        ImmutableArray<TextSpan> inserted
    )
    {
        var end = inserted
            .Where(span => span.OverlapsWith(new TextSpan(entry.RazorStart, entry.Length)))
            .Select(span => span.Start)
            .DefaultIfEmpty(entry.RazorEnd)
            .Min();
        return end > entry.RazorStart ? [entry with { Length = end - entry.RazorStart }] : [];
    }

    /// <summary>Where each of <paramref name="insertions"/>, in text order, lands in the copy they make.</summary>
    private static ImmutableArray<TextSpan> InCopy(ImmutableArray<TextChange> insertions)
    {
        return
        [
            .. insertions.Select(
                (insertion, index) =>
                    new TextSpan(
                        insertion.Span.Start + insertions.Take(index).Sum(Inserted),
                        Inserted(insertion)
                    )
            ),
        ];
    }

    private static int Inserted(TextChange insertion)
    {
        return insertion.NewText?.Length ?? 0;
    }

    private RazorMapping? EndingAt(int razorOffset)
    {
        foreach (var entry in mappings)
        {
            if (entry.RazorEnd == razorOffset)
            {
                return entry;
            }
        }

        return null;
    }

    private static bool Targets(PathIdentity paths, LineMapping mapping, string razorPath)
    {
        return !mapping.IsHidden
            && mapping.MappedSpan.HasMappedPath
            && paths.AreEqual(mapping.MappedSpan.Path, razorPath);
    }

    private static IEnumerable<RazorMapping> MeasureAll(
        LineMapping mapping,
        SourceText generated,
        SourceText razor
    )
    {
        return mapping.CharacterOffset is null && mapping.MappedSpan.Span.Start.Character == 0
                ? MeasureClassicLines(mapping, generated, razor)
            : Measure(mapping, generated, razor) is { } single ? [single]
            : [];
    }

    private static IEnumerable<RazorMapping> MeasureClassicLines(
        LineMapping mapping,
        SourceText generated,
        SourceText razor
    )
    {
        var genStart = mapping.Span.Start.Line;
        var genEnd =
            mapping.Span.End.Character == 0 ? mapping.Span.End.Line - 1 : mapping.Span.End.Line;
        var srcStart = mapping.MappedSpan.Span.Start.Line;
        for (var i = 0; genStart + i <= genEnd; i++)
        {
            if (MeasureClassicLine(generated, razor, genStart + i, srcStart + i) is { } entry)
            {
                yield return entry;
            }
        }
    }

    private static RazorMapping? MeasureClassicLine(
        SourceText generated,
        SourceText razor,
        int genLineIndex,
        int srcLineIndex
    )
    {
        if (genLineIndex >= generated.Lines.Count || srcLineIndex >= razor.Lines.Count)
        {
            return null;
        }
        var gLine = generated.Lines[genLineIndex];
        var sLine = razor.Lines[srcLineIndex];
        var indent = FirstNonWhitespace(generated, gLine);
        var fullLen = CommonLength(
            razor,
            sLine.Start,
            generated,
            gLine.Start,
            sLine.SpanIncludingLineBreak.Length
        );
        if (fullLen > indent)
        {
            return new RazorMapping(sLine.Start, gLine.Start, fullLen);
        }
        if (indent >= gLine.Span.Length || indent >= sLine.Span.Length)
        {
            return null;
        }
        var paddedLen = CommonLength(
            razor,
            sLine.Start + indent,
            generated,
            gLine.Start + indent,
            sLine.Span.Length - indent
        );
        return paddedLen > 0
            ? new RazorMapping(sLine.Start + indent, gLine.Start + indent, paddedLen)
            : null;
    }

    private static int FirstNonWhitespace(SourceText text, TextLine line)
    {
        var offset = 0;
        while (offset < line.Span.Length && char.IsWhiteSpace(text[line.Start + offset]))
        {
            offset++;
        }
        return offset;
    }

    private static RazorMapping? Measure(
        LineMapping mapping,
        SourceText generated,
        SourceText razor
    )
    {
        var razorSpan = mapping.MappedSpan.Span;
        if (!Fits(razor, razorSpan.Start) || !Fits(generated, mapping.Span.Start))
        {
            return null;
        }

        var razorStart = razor.Lines.GetPosition(razorSpan.Start);
        var generatedLine = generated.Lines[mapping.Span.Start.Line];
        var generatedStart = generatedLine.Start + (mapping.CharacterOffset ?? 0);
        var bound = Bound(razor, razorSpan.End) - razorStart;
        var length = CommonLength(razor, razorStart, generated, generatedStart, bound);
        return new RazorMapping(razorStart, generatedStart, length);
    }

    private static bool Fits(SourceText text, LinePosition position)
    {
        return position.Line < text.Lines.Count
            && position.Character <= text.Lines[position.Line].SpanIncludingLineBreak.Length;
    }

    private static int Bound(SourceText razor, LinePosition end)
    {
        return Fits(razor, end) ? razor.Lines.GetPosition(end) : razor.Length;
    }

    private static int CommonLength(
        SourceText razor,
        int razorStart,
        SourceText generated,
        int generatedStart,
        int bound
    )
    {
        // The bound never runs past the Razor text, so only the generated end needs a check.
        var length = 0;
        while (
            length < bound
            && generatedStart + length < generated.Length
            && razor[razorStart + length] == generated[generatedStart + length]
        )
        {
            length++;
        }

        return length;
    }
}
