using System.Text.Json;
using SharpLsp.Sidecar.Common.Ipc;

namespace SharpLsp.Sidecar.Common.Tests;

/// <summary>
/// [VERIFY-PROOFS]: the shipped framing, path and offered-list rules answer every input as the models
/// proved in <c>SharpLsp.Sidecar.Common.lean</c> do. The table is written by those models.
/// </summary>
public sealed class ProofConformanceTests
{
    [Fact]
    public async Task EveryFrameIsReadAsProved()
    {
        var rows = Rows("reads");
        foreach (var row in rows)
        {
            var stream = new MemoryStream(Bytes(row, "wire"));
            var transport = new FramedTransport(stream);
            await using var lease = transport.ConfigureAwait(true);
            if (Text(row, "outcome") == "refused")
            {
                _ = await Assert
                    .ThrowsAsync<InvalidDataException>(() => transport.ReadFrameAsync())
                    .ConfigureAwait(true);
                Assert.Equal(4, stream.Position);
                continue;
            }
            var payload = await transport.ReadFrameAsync().ConfigureAwait(true);
            Assert.Equal(Text(row, "outcome") == "frame" ? Bytes(row, "payload") : null, payload);
            Assert.Equal(row.GetProperty("rest").GetInt32(), stream.Length - stream.Position);
        }
        Assert.Equal(
            ["ended", "frame", "refused"],
            rows.Select(row => Text(row, "outcome")).Distinct().Order()
        );
    }

    [Fact]
    public async Task EveryDeliveredFrameIsWrittenBackAsTheSameBytes()
    {
        var delivered = Rows("reads").Where(row => Text(row, "outcome") == "frame").ToArray();
        Assert.NotEmpty(delivered);
        foreach (var row in delivered)
        {
            var stream = new MemoryStream();
            var transport = new FramedTransport(stream);
            await using var lease = transport.ConfigureAwait(true);
            await transport.WriteFrameAsync(Bytes(row, "payload")).ConfigureAwait(true);
            Assert.Equal(
                Bytes(row, "wire")[..^row.GetProperty("rest").GetInt32()],
                stream.ToArray()
            );
        }
    }

    [Fact]
    public async Task EveryConversationIsWrittenAndReadBackAsProved()
    {
        foreach (var row in Rows("talks"))
        {
            var stream = new MemoryStream();
            var transport = new FramedTransport(stream);
            await using var lease = transport.ConfigureAwait(true);
            foreach (var message in Messages(row, "sent"))
            {
                await transport.WriteFrameAsync(message).ConfigureAwait(true);
            }
            Assert.Equal(Bytes(row, "wire"), stream.ToArray());
            stream.Position = 0;
            foreach (var message in Messages(row, "read"))
            {
                Assert.Equal(
                    message,
                    await transport.ReadFrameAsync().ConfigureAwait(true)
                );
            }
            Assert.Null(await transport.ReadFrameAsync().ConfigureAwait(true));
        }
    }

    [Fact]
    public void EveryPathIsSpelledAsProved()
    {
        var project = NativePaths.Temp("conformance");
        Assert.All(Rows("paths"), row =>
        {
            Assert.Equal(Text(row, "slashed"), NativePaths.Slashed(Text(row, "path")));
            Assert.Equal(Text(row, "razor"), NativePaths.ToRazorProjectPath(Text(row, "path")));
            Assert.Equal(Text(row, "razor"), NativePaths.ToRazorProjectPath(Text(row, "razor")));
            Assert.Equal(
                Text(row, "module").Length == 0
                    ? null
                    : NativePaths.Resolve(project, Text(row, "module")),
                NativePaths.FromModulePath(project, Text(row, "path"))
            );
        });
    }

    [Fact]
    public void EveryNameAndExtendedPathIsCleanedAsProved()
    {
        Assert.All(Rows("names"), row =>
        {
            Assert.Equal(Text(row, "safe"), NativePaths.SafeName(Text(row, "name")));
            Assert.Equal(Text(row, "safe"), NativePaths.SafeName(Text(row, "safe")));
        });
        Assert.All(Rows("verbatim"), row =>
            Assert.Equal(Text(row, "stripped"), NativePaths.StripVerbatim(Text(row, "path")))
        );
    }

    [Fact]
    public void EveryNumberIsAnsweredFromItsOwnListAsProved()
    {
        Assert.All(Rows("offers"), row =>
        {
            var lists = new Signal<OfferedLists<int>>(new(0, []));
            var next = 0L;
            foreach (var (place, count) in row.GetProperty("counts").EnumerateArray().Index())
            {
                Assert.Equal(next, lists.Offer(count.GetInt32(), place));
                next += count.GetInt32();
            }
            var answers = row.GetProperty("answers").EnumerateArray().ToArray();
            Assert.Equal(next + 1, answers.Length);
            Assert.Null(lists.Value.Holding(-1));
            Assert.All(answers.Index(), answer =>
            {
                var list = lists.Value.Holding(answer.Index);
                long[] held = list is null ? [] : [list.Value, list.First];
                long[] proved =
                    answer.Item.ValueKind == JsonValueKind.Null
                        ? []
                        : [answer.Item[0].GetInt64(), answer.Item[1].GetInt64()];
                Assert.Equal(proved, held);
            });
        });
    }

    private static JsonElement[] Rows(string table)
    {
        var file = NativePaths.Join(AppContext.BaseDirectory, "sidecar-common-conformance.json");
        using var document = JsonDocument.Parse(File.ReadAllText(file));
        var rows = document.RootElement.Clone().GetProperty(table).EnumerateArray().ToArray();
        Assert.NotEmpty(rows);
        return rows;
    }

    private static string Text(JsonElement row, string field)
    {
        return row.GetProperty(field).GetString()!;
    }

    private static byte[] Bytes(JsonElement row, string field)
    {
        return Bytes(row.GetProperty(field));
    }

    private static byte[] Bytes(JsonElement list)
    {
        return [.. list.EnumerateArray().Select(value => value.GetByte())];
    }

    private static byte[][] Messages(JsonElement row, string field)
    {
        return [.. row.GetProperty(field).EnumerateArray().Select(Bytes)];
    }
}
