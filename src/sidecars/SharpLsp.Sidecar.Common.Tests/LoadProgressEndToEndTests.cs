using MessagePack;
using SharpLsp.Sidecar.Common.Ipc;
using SharpLsp.Sidecar.Common.Messages;
using ByteResult = Outcome.Result<byte[], string>;

namespace SharpLsp.Sidecar.Common.Tests;

/// <summary>
/// <c>workspace/progress</c> over a real IPC socket: every step of an open goes to
/// a host that accepts unsolicited IPC, stamped with that open's target, and all of
/// them arrive before <c>workspace/initializationComplete</c> and the open's answer,
/// even when the load reports from many threads at once. A host that accepts no
/// notifications, and any step reported outside an open, gets nothing.
/// Implements [PERF-PROGRESSIVE-LOAD].
/// </summary>
[Collection("SerilogGlobalLogger")]
public sealed class LoadProgressEndToEndTests
{
    private const int Projects = 24;

    private sealed class LoadingHost : SidecarHost
    {
        private readonly SidecarState _state;
        private bool _announces;

        public LoadingHost(SidecarState state)
            : base(state)
        {
            _state = state;
            Register("announce", (_, ct) =>
            {
                _announces = true;
                return Task.FromResult(Serialized("ok"));
            });
            RegisterWorkspaceOpen(LoadAsync, () => _announces);
        }

        /// One restore step, then every project loading concurrently.
        private async Task<ByteResult> LoadAsync(byte[] payload, CancellationToken ct)
        {
            _state.Report("restoring", "/w/Restored.csproj", 1, 1);
            await Parallel
                .ForAsync(1, Projects + 1, ct, async (index, _) =>
                {
                    await Task.Yield();
                    _state.Report("loaded", $"/w/P{index}.csproj", index, Projects);
                })
                .ConfigureAwait(false);
            return new ByteResult.Ok<byte[], string>(payload);
        }
    }

    [Fact]
    public async Task Every_load_step_names_its_open_and_arrives_before_the_answer()
    {
        var socketPath = IpcConnection.GenerateSocketPath($"progress-{Guid.NewGuid():N}");
        var state = new SidecarState();
        var host = new LoadingHost(state);
        await using (host.ConfigureAwait(false))
        {
            var runTask = host.RunAsync(socketPath);
            var stream = await SidecarHostEndToEndTests
                .ConnectWithRetryAsync(socketPath)
                .ConfigureAwait(true);
            var client = new FramedTransport(stream);
            await using (client.ConfigureAwait(false))
            {
                // 1. A host that accepts no notifications gets the answer alone.
                var quiet = await OpenAsync(client, 1, "/w/Quiet.sln").ConfigureAwait(true);
                Assert.Empty(quiet.Notifications);
                Assert.Null(quiet.Answer.Error);
                Assert.Equal(
                    "/w/Quiet.sln",
                    MessagePackSerializer.Deserialize<string>(quiet.Answer.Payload)
                );

                // 2. Once it accepts them, every step comes first, stamped with the open.
                var accepted = await SendAsync(
                        client,
                        SidecarHostEndToEndTests.Request(2, "announce")
                    )
                    .ConfigureAwait(true);
                Assert.Null(accepted.Error);
                var big = await OpenAsync(client, 3, "/w/Big.sln").ConfigureAwait(true);
                AssertSteps(big, "/w/Big.sln");

                // 3. A step reported outside any open reaches no one.
                state.Report("loaded", "/w/Stray.csproj", 1, 1);
                var pong = await SendAsync(client, SidecarHostEndToEndTests.Request(4, "ping"))
                    .ConfigureAwait(true);
                Assert.Equal(4u, pong.Id);
                Assert.Equal("pong", MessagePackSerializer.Deserialize<string>(pong.Payload));

                // 4. The next open's steps name the next open, never the last.
                var other = await OpenAsync(client, 5, "/w/Other.slnx").ConfigureAwait(true);
                AssertSteps(other, "/w/Other.slnx");

                await client
                    .WriteFrameAsync(
                        MessagePackSerializer.Serialize(
                            SidecarHostEndToEndTests.Request(6, "shutdown")
                        )
                    )
                    .ConfigureAwait(true);
                await runTask.WaitAsync(TimeSpan.FromSeconds(10)).ConfigureAwait(true);
            }
        }
    }

    /// One restore step, every project once counted 1..total, then completion, then the answer.
    private static void AssertSteps(Opened opened, string target)
    {
        var steps = opened
            .Notifications.TakeWhile(n => n.Method == "workspace/progress")
            .Select(n =>
                MessagePackSerializer.Deserialize<(
                    string Phase,
                    string Project,
                    int Done,
                    int Total,
                    string Target
                )>(n.Payload)
            )
            .ToList();
        Assert.Equal(Projects + 1, steps.Count);
        Assert.All(steps, step => Assert.Equal(target, step.Target));
        var (_, restoredProject, restoredDone, restoredTotal, _) = Assert.Single(steps, step =>
            step.Phase == "restoring"
        );
        Assert.Equal(("/w/Restored.csproj", 1, 1), (restoredProject, restoredDone, restoredTotal));
        var loaded = steps.Where(step => step.Phase == "loaded").ToList();
        Assert.Equal(Enumerable.Range(1, Projects), loaded.Select(step => step.Done).Order());
        Assert.All(loaded, step => Assert.Equal(Projects, step.Total));
        Assert.Equal(
            Projects,
            loaded.Select(step => step.Project).Distinct(StringComparer.Ordinal).Count()
        );
        Assert.Equal(Projects + 2, opened.Notifications.Count);
        Assert.Equal("workspace/initializationComplete", opened.Notifications[^1].Method);
        Assert.Null(opened.Answer.Error);
        Assert.Equal(target, MessagePackSerializer.Deserialize<string>(opened.Answer.Payload));
    }

    private sealed record Opened(IReadOnlyList<Envelope> Notifications, Envelope Answer);

    /// Send <c>workspace/open</c> for <paramref name="target" /> and read until its answer.
    private static async Task<Opened> OpenAsync(FramedTransport client, uint id, string target)
    {
        var payload = MessagePackSerializer.Serialize(target);
        await client
            .WriteFrameAsync(
                MessagePackSerializer.Serialize(
                    SidecarHostEndToEndTests.Request(id, "workspace/open", payload)
                )
            )
            .ConfigureAwait(true);
        var notifications = new List<Envelope>();
        while (true)
        {
            var frame = await client.ReadFrameAsync().ConfigureAwait(true);
            Assert.NotNull(frame);
            var envelope = MessagePackSerializer.Deserialize<Envelope>(frame);
            if (envelope.Id == id)
            {
                return new Opened(notifications, envelope);
            }
            Assert.Null(envelope.Id);
            notifications.Add(envelope);
        }
    }

    private static async Task<Envelope> SendAsync(FramedTransport client, Envelope request)
    {
        await client.WriteFrameAsync(MessagePackSerializer.Serialize(request)).ConfigureAwait(true);
        var frame = await client.ReadFrameAsync().ConfigureAwait(true);
        Assert.NotNull(frame);
        return MessagePackSerializer.Deserialize<Envelope>(frame);
    }
}
