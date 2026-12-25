using SharpLsp.Sidecar.Common;
using SharpLsp.Sidecar.CSharp.Workspace;

namespace SharpLsp.Sidecar.CSharp.Tests;

/// <summary>
/// An accepted completion gets the <c>using</c> of the item the user chose, also when the
/// compiler listed again before the accept reached it; an item whose list is gone gets none,
/// never another item's. Real project, real Roslyn import completion.
/// Implements [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN] (GitHub #756).
/// </summary>
public sealed class CompletionListTests : IDisposable
{
    //  L6  `Cons`: a statement, where types, locals and members are listed
    //  L8  between two members, where only types and keywords are
    private const string Source =
        "namespace S;\n\npublic class Order\n{\n    public void Ship()\n    {\n"
        + "        Cons\n    }\n    \n    public int Total;\n}\n";

    private readonly string _root = NativePaths.Temp($"sharplsp-lists-{Guid.NewGuid():N}");
    private readonly string _project;
    private readonly string _source;

    public CompletionListTests()
    {
        _ = Directory.CreateDirectory(_root);
        _project = NativePaths.Join(_root, "Lists.csproj");
        _source = NativePaths.Join(_root, "Order.cs");
        File.WriteAllText(
            _project,
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>"
                + "<TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>"
        );
        File.WriteAllText(_source, Source);
    }

    public void Dispose()
    {
        Directory.Delete(_root, recursive: true);
    }

    [Fact]
    public async Task An_item_resolves_from_its_own_list_and_never_from_another()
    {
        using var manager = new WorkspaceManager();
        var opened = await manager.OpenAsync(_project);
        Assert.False(opened.IsError, opened.Match(_ => "ok", error => error));

        // 1. Two lists that differ, each with an item its file has not imported.
        var statement = await ListAsync(manager, line: 6, character: 12);
        var console = Imported(statement, "Console", "System");
        Assert.Equal(["using System;"], await UsingsAsync(manager, console));
        var member = await ListAsync(manager, line: 8, character: 4);
        var builder = Imported(member, "StringBuilder", "System.Text");
        Assert.NotEqual(statement.Count, member.Count);

        // 2. No index names an item of both, and each still resolves to its own `using`,
        // in whatever order the editor asks.
        Assert.Empty(statement.Select(item => item.Index).Intersect(member.Select(At)));
        Assert.Equal(["using System;"], await UsingsAsync(manager, console));
        Assert.Equal(["using System.Text;"], await UsingsAsync(manager, builder));
        Assert.Equal(["using System;"], await UsingsAsync(manager, console));

        // 3. Once enough newer lists exist the first is gone: its item adds nothing.
        for (var newer = 2; newer <= OfferedLists<OfferedCompletions>.Kept; newer++)
        {
            Assert.Equal(["using System;"], await UsingsAsync(manager, console));
            _ = await ListAsync(manager, line: 6, character: 12);
        }
        Assert.Empty(await UsingsAsync(manager, console));
        Assert.Equal(["using System.Text;"], await UsingsAsync(manager, builder));

        // 4. An index nothing was offered under adds nothing either.
        Assert.Empty(await UsingsAsync(manager, console with { Index = -1 }));
        Assert.Empty(await UsingsAsync(manager, console with { Index = long.MaxValue }));
    }

    private static long At(CompletionItem item)
    {
        return item.Index;
    }

    private static CompletionItem Imported(
        List<CompletionItem> items,
        string label,
        string containing
    )
    {
        return Assert.Single(items, item =>
            item.Label == label && item.Detail == $"(import) {containing}"
        );
    }

    private async Task<List<CompletionItem>> ListAsync(
        WorkspaceManager manager,
        int line,
        int character
    )
    {
        var listed = await manager.GetCompletionsAsync(_source, line, character);
        Assert.False(listed.IsError, listed.Match(_ => "ok", error => error));
        return listed.Match(items => items, _ => []);
    }

    private static async Task<List<string>> UsingsAsync(
        WorkspaceManager manager,
        CompletionItem item
    )
    {
        var resolved = await manager.ResolveCompletionAsync(item.Index, CancellationToken.None);
        return [.. resolved.AdditionalEdits.Select(edit => edit.NewText.Trim())];
    }
}
