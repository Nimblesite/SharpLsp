using MessagePack;
using Serilog.Core;
using Serilog.Events;
using SharpLsp.Sidecar.Common.Ipc;
using static SharpLsp.Sidecar.Common.Tests.SidecarHostEndToEndTests;
using ByteResult = Outcome.Result<byte[], string>;

namespace SharpLsp.Sidecar.Common.Tests;

/// <summary>
/// End-to-end IPC coverage for built-in control handlers (<c>logging/configure</c>,
/// <c>workspace/activeDocument</c>) and <see cref="SidecarHost.NotifyAsync{T}" /> error
/// paths. Implements [SIDECAR-OBSERVABILITY] (#564) and [PERF-PROGRESSIVE-LOAD].
/// </summary>
[Collection("SerilogGlobalLogger")]
public sealed class SidecarHostControlTests
{
    private sealed class Unserializable;

    private sealed class ControlHost(SidecarState state) : SidecarHost(state)
    {
        public SidecarState State { get; } = state;

        public Task<ByteResult> NotifyForTestAsync<T>(string method, T value)
        {
            return NotifyAsync(method, value);
        }
    }

    [Fact]
    public async Task Host_handles_logging_configure_active_document_and_notify_errors_over_ipc()
    {
        var socketPath = IpcConnection.GenerateSocketPath($"host-cfg-{Guid.NewGuid():N}");
        var host = new ControlHost(new SidecarState());
        var levelSwitch = new LoggingLevelSwitch(LogEventLevel.Fatal);
        host.AttachLogSwitch(levelSwitch);

        // Sending a notification before any client connects fails cleanly.
        var idleNotify = await host.NotifyForTestAsync("workspace/progress", "idle")
            .ConfigureAwait(true);
        Assert.True(idleNotify.IsError);
        Assert.Contains("unavailable", !idleNotify, StringComparison.OrdinalIgnoreCase);

        await using (host.ConfigureAwait(false))
        {
            var runTask = host.RunAsync(socketPath);
            var stream = await ConnectWithRetryAsync(socketPath).ConfigureAwait(true);
            var client = new FramedTransport(stream);
            await using (client.ConfigureAwait(false))
            {
                await AssertLoggingConfigureAsync(client, host.State, levelSwitch)
                    .ConfigureAwait(true);
                await AssertActiveDocumentAsync(client, host.State).ConfigureAwait(true);

                // Connected notification with an unserializable payload fails without crashing.
                var badNotify = await host.NotifyForTestAsync(
                        "workspace/progress",
                        new Unserializable()
                    )
                    .ConfigureAwait(true);
                Assert.True(badNotify.IsError);

                var ack = await RoundTripAsync(client, Request(99, "shutdown"))
                    .ConfigureAwait(true);
                Assert.Null(ack.Error);
                Assert.Equal("ok", MessagePackSerializer.Deserialize<string>(ack.Payload));
                await runTask.WaitAsync(TimeSpan.FromSeconds(10)).ConfigureAwait(true);
            }
        }
    }

    private static async Task AssertLoggingConfigureAsync(
        FramedTransport client,
        SidecarState state,
        LoggingLevelSwitch levelSwitch
    )
    {
        var debug = await RoundTripAsync(
                client,
                Request(1, "logging/configure", MessagePackSerializer.Serialize("Debug"))
            )
            .ConfigureAwait(true);
        Assert.Null(debug.Error);
        Assert.Equal("Debug", MessagePackSerializer.Deserialize<string>(debug.Payload));
        Assert.Equal(LogEventLevel.Debug, state.LogLevel.Value);
        Assert.Equal(LogEventLevel.Debug, levelSwitch.MinimumLevel);

        var warning = await RoundTripAsync(
                client,
                Request(2, "logging/configure", MessagePackSerializer.Serialize("Warning"))
            )
            .ConfigureAwait(true);
        Assert.Null(warning.Error);
        Assert.Equal("Warning", MessagePackSerializer.Deserialize<string>(warning.Payload));
        Assert.Equal(LogEventLevel.Warning, levelSwitch.MinimumLevel);

        var invalid = await RoundTripAsync(client, Request(3, "logging/configure", [0xC1]))
            .ConfigureAwait(true);
        Assert.NotNull(invalid.Error);
        Assert.Equal(LogEventLevel.Warning, state.LogLevel.Value);
    }

    private static async Task AssertActiveDocumentAsync(FramedTransport client, SidecarState state)
    {
        var docPath = NativePaths.Temp("active-doc.fs");
        var set = await RoundTripAsync(
                client,
                Request(4, "workspace/activeDocument", MessagePackSerializer.Serialize(docPath))
            )
            .ConfigureAwait(true);
        Assert.Null(set.Error);
        Assert.Equal("ok", MessagePackSerializer.Deserialize<string>(set.Payload));
        Assert.Equal(NativePaths.NormalizeFullPath(docPath), state.ActiveDocument.Value);

        var clear = await RoundTripAsync(
                client,
                Request(5, "workspace/activeDocument", MessagePackSerializer.Serialize("   "))
            )
            .ConfigureAwait(true);
        Assert.Null(clear.Error);
        Assert.Null(state.ActiveDocument.Value);

        var invalid = await RoundTripAsync(client, Request(6, "workspace/activeDocument", [0xC1]))
            .ConfigureAwait(true);
        Assert.NotNull(invalid.Error);
    }
}
