using System.Collections.Immutable;
using Serilog;
using SharpLsp.Sidecar.Common;

namespace SharpLsp.Sidecar.CSharp.Debugging;

/// <summary>
/// Owns Roslyn Edit-and-Continue baselines for active debug sessions.
/// Implements [DEBUG-FEATURES-HOT-RELOAD]: one <see cref="HotReloadSession" />
/// per debug session, addressed by the id handed out at start. The registry is
/// capped: a client that vanished mid-start can never leak workspaces beyond
/// <paramref name="maxSessions" /> — the oldest session is evicted first.
/// </summary>
/// <param name="sessions">The live sessions, oldest first.</param>
/// <param name="maxSessions">Upper bound on concurrently held baselines.</param>
internal sealed class HotReloadSessionRegistry(
    Signal<ImmutableList<HotReloadSession>> sessions,
    int maxSessions = 4
)
{
    public async Task<HotReloadResponse> HandleAsync(HotReloadRequest request, CancellationToken ct)
    {
        return request.Action switch
        {
            "start" => await StartAsync(
                    Required(request.ProjectPath, "projectPath"),
                    request.Capabilities ?? ["Baseline"],
                    ct
                )
                .ConfigureAwait(false),
            "update" => await Find(ParseSession(request.SessionId))
                .UpdateAsync(DocumentsOf(request), ct)
                .ConfigureAwait(false),
            "commit" => await Find(ParseSession(request.SessionId))
                .CommitAsync()
                .ConfigureAwait(false),
            "discard" => await Find(ParseSession(request.SessionId))
                .DiscardAsync()
                .ConfigureAwait(false),
            "end" => await EndAsync(ParseSession(request.SessionId)).ConfigureAwait(false),
            _ => throw new InvalidOperationException(
                $"Unknown hot reload action '{request.Action}'."
            ),
        };
    }

    /// <summary>The saved batch: the multi-document list, or the legacy single file.</summary>
    private static List<HotReloadDocument> DocumentsOf(HotReloadRequest request)
    {
        return request.Documents is { Count: > 0 }
            ? request.Documents
            :
            [
                new HotReloadDocument
                {
                    FilePath = Required(request.FilePath, "filePath"),
                    NewText = Required(request.NewText, "newText"),
                },
            ];
    }

    private async Task<HotReloadResponse> StartAsync(
        string projectPath,
        List<string> capabilities,
        CancellationToken ct
    )
    {
        // The signal owns the session from here, as it owns every other live one.
        var opened = ImmutableList<HotReloadSession>.Empty.Add(
            await HotReloadSession
                .CreateAsync(projectPath, [.. capabilities], ct)
                .ConfigureAwait(false)
        );
        _ = sessions.Update(live => live.AddRange(opened));

        await EvictBeyondCapAsync().ConfigureAwait(false);
        return opened[0].Response("started", [], []);
    }

    /// <summary>Dispose whatever the cap pushed out, oldest first.</summary>
    private async Task EvictBeyondCapAsync()
    {
        foreach (var stale in TakeBeyondCap())
        {
            Log.Warning("Hot reload evicting stale session {Id}", stale.Id);
            await stale.DisposeAsync().ConfigureAwait(false);
        }
    }

    private ImmutableList<HotReloadSession> TakeBeyondCap()
    {
        ImmutableList<HotReloadSession> evicted = [];
        _ = sessions.Update(live =>
        {
            var excess = Math.Max(0, live.Count - maxSessions);
            evicted = live.GetRange(0, excess);
            return live.RemoveRange(0, excess);
        });
        return evicted;
    }

    private async Task<HotReloadResponse> EndAsync(Guid id)
    {
        HotReloadSession? ended = null;
        _ = sessions.Update(live =>
        {
            ended = live.Find(session => session.Id == id);
            return ended is null ? live : live.Remove(ended);
        });
        var session = ended ?? throw Unknown(id);
        var response = session.Response("ended", [], []);
        await session.DisposeAsync().ConfigureAwait(false);
        return response;
    }

    private HotReloadSession Find(Guid id)
    {
        return sessions.Value.Find(session => session.Id == id) ?? throw Unknown(id);
    }

    private static InvalidOperationException Unknown(Guid id)
    {
        return new($"Unknown hot reload session '{id}'.");
    }

    private static string Required(string? value, string name)
    {
        return string.IsNullOrWhiteSpace(value)
            ? throw new InvalidOperationException($"Hot reload requires '{name}'.")
            : value;
    }

    private static Guid ParseSession(string? value)
    {
        return Guid.TryParse(value, out var id)
            ? id
            : throw new InvalidOperationException("Hot reload requires a valid 'sessionId'.");
    }
}
