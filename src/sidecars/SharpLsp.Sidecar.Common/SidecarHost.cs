using MessagePack;
using Serilog;
using Serilog.Core;
using SharpLsp.Sidecar.Common.Ipc;
using SharpLsp.Sidecar.Common.Logging;
using SharpLsp.Sidecar.Common.Messages;
using SharpLsp.Sidecar.Common.Supervision;
using ByteResult = Outcome.Result<byte[], string>;
using SupervisionResult = Outcome.Result<bool, string>;

namespace SharpLsp.Sidecar.Common;

/// <summary>
/// Base class for sidecar processes. Handles socket lifecycle,
/// message dispatch, ping/pong health checks, and graceful shutdown.
/// Managed listener/dispatch portion of [SIDECAR-ARCHITECTURE-OWNERSHIP].
/// </summary>
public abstract partial class SidecarHost : IAsyncDisposable
{
    /// After this many consecutive message-loop failures the host gives up
    /// instead of hot-looping. A transport broken mid-frame makes every
    /// subsequent read throw rather than return the EOF sentinel, which would
    /// otherwise spin at 100% CPU flooding the log forever (GitHub #153).
    private const int MaxConsecutiveMessageFailures = 8;

    /// Ceiling on writing one response. A peer that stopped reading must not
    /// hold the loop — or the shutdown acknowledgement — forever
    /// ([SIDECAR-SHUTDOWN-ACK]).
    private static readonly TimeSpan ResponseWriteBudget = TimeSpan.FromSeconds(5);

    /// How long a sidecar whose host died may take to stop on its own before it
    /// is forced out — a wedged handler must not keep it alive ([SIDECAR-PROCESS-PARENT]).
    private static readonly TimeSpan ParentExitGrace = TimeSpan.FromSeconds(2);

    private static readonly SupervisionResult Supervised = new SupervisionResult.Ok<bool, string>(
        true
    );

    private readonly MessageRouter _router = new();
    private readonly CancellationTokenSource _shutdownCts = new();

    /// Completes once the sidecar is disposed: one that stopped and released
    /// everything on its own is never forced out ([SIDECAR-PROCESS-PARENT]).
    private readonly TaskCompletionSource _stopped = new(
        TaskCreationOptions.RunContinuationsAsynchronously
    );
    private IpcListener? _listener;
    private FramedTransport? _transport;
    private ParentProcessWatchdog? _watchdog;
    private IDisposable? _quietCompaction;
    private IDisposable? _logSubscription;

    /// Set by the shutdown handler; the loop acts on it only once the
    /// handler's acknowledgement is flushed ([SIDECAR-SHUTDOWN-ACK]).
    private bool _stopRequested;

    /// <summary>
    /// True when the sidecar could not bind its endpoint and never reached
    /// READY. The process entry point maps this to a non-zero exit code so the
    /// failure is visible to the host instead of an opaque clean exit
    /// (GitHub #150, [DIST-FAILURE-UX]).
    /// </summary>
    public bool StartupFailed { get; private set; }

    private readonly SidecarState _state;

    /// <summary>Initializes the host over its root of state, and its built-in handlers.</summary>
    /// <param name="state">What this sidecar remembers. [SHARPLSP-ARCHITECTURE-STATE]</param>
    protected SidecarHost(SidecarState state)
    {
        _state = state;
        _router.Register("ping", HandlePingAsync);
        _router.Register("shutdown", HandleShutdownAsync);
        _router.Register("logging/configure", HandleConfigureLoggingAsync);
        _router.Register("workspace/activeDocument", HandleActiveDocumentAsync);
    }

    private Task<ByteResult> HandleActiveDocumentAsync(byte[] payload, CancellationToken ct)
    {
        try
        {
            var path = MessagePackSerializer.Deserialize<string?>(payload);
            _state.ActiveDocument.Value = string.IsNullOrWhiteSpace(path)
                ? null
                : NativePaths.NormalizeFullPath(path);
            var response = MessagePackSerializer.Serialize("ok");
            return Task.FromResult<ByteResult>(new ByteResult.Ok<byte[], string>(response));
        }
        catch (Exception ex)
        {
            return Task.FromResult(ByteResult.Failure(ex.Message));
        }
    }

    /// <summary>
    /// Drive <paramref name="levelSwitch" /> from this sidecar's reactive
    /// <see cref="SidecarState.LogLevel" /> so <c>logging/configure</c> updates
    /// Serilog live without static state (#564). [SIDECAR-OBSERVABILITY]
    /// </summary>
    public void AttachLogSwitch(LoggingLevelSwitch levelSwitch)
    {
        _logSubscription?.Dispose();
        levelSwitch.MinimumLevel = _state.LogLevel.Value;
        _logSubscription = _state.LogLevel.Subscribe(level => levelSwitch.MinimumLevel = level);
    }

    private Task<ByteResult> HandleConfigureLoggingAsync(byte[] payload, CancellationToken ct)
    {
        try
        {
            var requested = MessagePackSerializer.Deserialize<string>(payload);
            var level = SidecarLog.HostLevel(requested);
            _state.LogLevel.Value = level;
            var response = MessagePackSerializer.Serialize(level.ToString());
            return Task.FromResult<ByteResult>(new ByteResult.Ok<byte[], string>(response));
        }
        catch (Exception ex)
        {
            return Task.FromResult(ByteResult.Failure(ex.Message));
        }
    }

    /// <summary>Register language-specific handlers.</summary>
    protected void Register(
        string method,
        Func<byte[], CancellationToken, Task<ByteResult>> handler
    )
    {
        _router.Register(method, handler);
    }

    /// <summary>Announce successful compiler loading to hosts accepting unsolicited IPC.</summary>
    protected void RegisterWorkspaceOpen(
        Func<byte[], CancellationToken, Task<ByteResult>> handler,
        Func<bool> notificationsSupported
    )
    {
        Register("workspace/open", async (payload, ct) =>
        {
            var announces = notificationsSupported();
            // Load steps go to a host accepting unsolicited IPC as they happen,
            // and only during this open. Every step is flushed before the open
            // answers, so none arrives after the load is done. [PERF-PROGRESSIVE-LOAD]
            var sent = new System.Collections.Concurrent.ConcurrentQueue<Task>();
            var target = OpenTarget(payload);
            var announcing = announces
                ? _state.Progress.Subscribe(step =>
                    sent.Enqueue(NotifyProgressAsync(step, target, ct))
                )
                : null;
            ByteResult opened;
            try
            {
                opened = await handler(payload, ct).ConfigureAwait(false);
            }
            finally
            {
                announcing?.Dispose();
                await Task.WhenAll(sent).ConfigureAwait(false);
            }
            return await CompleteWorkspaceAsync(opened, announces, ct).ConfigureAwait(false);
        });
    }

    /// Send one step of the open of <paramref name="target" />.
    private Task NotifyProgressAsync(LoadProgressEvent? step, string target, CancellationToken ct)
    {
        // Tuples encode as positional arrays in the typeDiagram model's field order.
        return step is null
            ? Task.CompletedTask
            : NotifyAsync(
                "workspace/progress",
                (step.phase, step.project, step.done, step.total, target),
                ct
            );
    }

    /// The path a <c>workspace/open</c> payload names; empty when it names none.
    private static string OpenTarget(byte[] payload)
    {
        try
        {
            return MessagePackSerializer.Deserialize<string>(payload) ?? "";
        }
        catch (MessagePackSerializationException)
        {
            return "";
        }
    }

    // Implements [DIAG-IPC-INITIALIZED]; failed opens never announce completion.
    private async Task<ByteResult> CompleteWorkspaceAsync(
        ByteResult result,
        bool notificationsSupported,
        CancellationToken ct
    )
    {
        if (result.IsError || !notificationsSupported)
        {
            return result;
        }
        var notification = await NotifyAsync("workspace/initializationComplete", string.Empty, ct)
            .ConfigureAwait(false);
        return notification.IsError ? notification : result;
    }

    /// <summary>Send a sidecar-originated IPC notification, including while idle.</summary>
    protected async Task<ByteResult> NotifyAsync<T>(
        string method,
        T value,
        CancellationToken ct = default
    )
    {
        try
        {
            if (_transport is not { } transport)
            {
                return ByteResult.Failure("Sidecar notification transport unavailable");
            }
            var payload = MessagePackSerializer.Serialize(value);
            await WriteResponseAsync(
                    transport,
                    new Envelope { Method = method, Payload = payload },
                    ct
                )
                .ConfigureAwait(false);
            return new ByteResult.Ok<byte[], string>(payload);
        }
        catch (Exception error)
        {
            Log.Warning(error, "Sidecar notification failed for {Method}", method);
            return ByteResult.Failure(error.Message);
        }
    }

    /// <summary>Run an unsupervised sidecar (no host PID): listen, accept, dispatch until shutdown.</summary>
    public Task RunAsync(string socketPath)
    {
        return RunAsync(new SidecarStartupOptions(socketPath, null));
    }

    /// <summary>
    /// Run the sidecar: install supervision when a host PID is supplied, then
    /// listen, accept, dispatch until shutdown or host exit.
    /// </summary>
    public async Task RunAsync(SidecarStartupOptions options)
    {
        try
        {
            await StartAndServeAsync(options).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        { /* clean shutdown */
        }
        catch (Exception ex)
        {
            Log.Error(ex, "Sidecar terminated with an unexpected error");
        }
    }

    private async Task StartAndServeAsync(SidecarStartupOptions options)
    {
        var supervision = options.ParentPid is { } parentPid ? Supervise(parentPid) : Supervised;
        if (supervision.IsError)
        {
            var error = supervision.Match(_ => string.Empty, e => e);
            await ReportStartupFailureAsync("supervision", error).ConfigureAwait(false);
            return;
        }

        var listenerResult = IpcConnection.CreateListener(options.Endpoint);
        if (listenerResult.IsError)
        {
            await ReportStartupFailureAsync("listener", !listenerResult).ConfigureAwait(false);
            return;
        }

        _listener = +listenerResult;
        await AcceptAndRunLoopAsync().ConfigureAwait(false);
    }

    /// <summary>Shuts down the sidecar and releases all resources.</summary>
    public async ValueTask DisposeAsync()
    {
        _watchdog?.Dispose();
        _quietCompaction?.Dispose();
        _logSubscription?.Dispose();
        await CloseAsync().ConfigureAwait(false);
        await DisposeCoreAsync().ConfigureAwait(false);
        _shutdownCts.Dispose();
        SidecarLog.Shutdown();
        _watchdog?.TerminateAbandonedProcessGroup();
        _ = _stopped.TrySetResult();
        GC.SuppressFinalize(this);
    }

    /// <summary>
    /// Release what a concrete sidecar owns — a workspace, and any process it started
    /// — once the connection is closed and before the log is. The process entry point
    /// disposes the sidecar the moment its message loop ends, so anything not released
    /// here outlives the sidecar.
    /// </summary>
    protected virtual ValueTask DisposeCoreAsync()
    {
        return ValueTask.CompletedTask;
    }

    /// <summary>
    /// Stop dispatch, then close the connection and the listener. An
    /// acknowledged shutdown ends here, so the peer reads end of stream, and
    /// disposal ends here again: closing twice is harmless, and a cancelled
    /// source is never cancelled twice — disposal cancels before it disposes,
    /// so this never touches a disposed one.
    /// </summary>
    private async Task CloseAsync()
    {
        if (!_shutdownCts.IsCancellationRequested)
        {
            await _shutdownCts.CancelAsync().ConfigureAwait(false);
        }

        if (_transport is not null)
        {
            await _transport.DisposeAsync().ConfigureAwait(false);
        }

        if (_listener is not null)
        {
            await _listener.DisposeAsync().ConfigureAwait(false);
        }
    }

    /// <summary>
    /// Contain descendants and watch the host before binding, so neither a hard
    /// host death nor a hard sidecar kill leaks this process tree or its
    /// endpoint. Implements [SIDECAR-PROCESS-PARENT] and [SIDECAR-PROCESS-TREE] (GitHub #163).
    /// </summary>
    private SupervisionResult Supervise(int parentPid)
    {
        // Validate the parent first: a sidecar whose host is already gone fails
        // before it joins a job or binds anything.
        var watchdog = ParentProcessWatchdog.Start(parentPid, OnParentExit);
        _watchdog = watchdog.Match<ParentProcessWatchdog?>(w => w, _ => null);
        if (watchdog.IsError)
        {
            return watchdog.Match(_ => Supervised, SupervisionResult.Failure);
        }

        // A hosted sidecar hands its memory back once it goes quiet. [SIDECAR-PROCESS-MEMORY]
        _quietCompaction = QuietCompaction.Start();
        Log.Information("Sidecar supervised by host {ParentPid}", parentPid);
        return EnsureContained();
    }

    /// Join a job that only process exit closes ([SIDECAR-PROCESS-TREE]).
    private static SupervisionResult EnsureContained()
    {
        return ProcessContainment
            .ContainCurrentProcess()
            .Match(
                containment =>
                {
                    containment.KeepUntilExit();
                    return Supervised;
                },
                error => SupervisionResult.Failure($"process containment failed: {error}")
            );
    }

    private void OnParentExit()
    {
        _ = StopAfterParentExitAsync();
    }

    /// Stop dispatch so the entry point exits normally; force the exit if a
    /// wedged handler keeps the loop alive past the grace period.
    private async Task StopAfterParentExitAsync()
    {
        try
        {
            await _shutdownCts.CancelAsync().ConfigureAwait(false);
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        var grace = Task.Delay(ParentExitGrace);
        if (await Task.WhenAny(_stopped.Task, grace).ConfigureAwait(false) != grace)
        {
            return;
        }

        Log.Fatal("Sidecar still running {Grace} after host exit; forcing exit", ParentExitGrace);
        if (_listener is not null)
        {
            await _listener.DisposeAsync().ConfigureAwait(false);
        }
        SidecarLog.Shutdown();
        _watchdog?.TerminateAbandonedProcessGroup();
        Environment.Exit(1);
    }

    /// <summary>
    /// Announce a fatal startup failure on stderr — which the Rust host inherits
    /// into its own log — and flag the process for a non-zero exit. Without this
    /// a bind failure is visible only in a temp-file log, the opacity that made
    /// GitHub #110 take multiple log uploads to diagnose. Listener-bind failure
    /// path for [SIDECAR-STARTUP-FAILURE] and [DIST-FAILURE-UX] (GitHub #150).
    /// </summary>
    private async Task ReportStartupFailureAsync(string category, string error)
    {
        StartupFailed = true;
        Log.Error("Sidecar {Category} failed: {Error}", category, error);
        await Console
            .Error.WriteLineAsync(
                $"FATAL: sidecar {category} failed: {error}. See logs in {SidecarLog.LogDirectory}"
            )
            .ConfigureAwait(false);
        await Console.Error.FlushAsync().ConfigureAwait(false);
    }

    private async Task AcceptAndRunLoopAsync()
    {
        // TODO [SIDECAR-STARTUP-HANDSHAKE]: emit the versioned READY JSON record.
        // Advertise the path the listener actually bound, not the requested one:
        // an overlong Unix endpoint is relocated, and the host connects to the
        // echoed path verbatim (GitHub #154).
        Console.WriteLine($"READY:{_listener!.BoundEndpoint}");
        await Console.Out.FlushAsync().ConfigureAwait(false);

        var stream = await _listener.AcceptStreamAsync(_shutdownCts.Token).ConfigureAwait(false);
        _transport = new FramedTransport(stream);

        await MessageLoopAsync(_transport).ConfigureAwait(false);
        if (_stopRequested)
        {
            // The acknowledgement is flushed: only now stop dispatch and close,
            // so the process exits zero with the peer already answered.
            await CloseAsync().ConfigureAwait(false);
        }
    }

    private async Task MessageLoopAsync(FramedTransport transport)
    {
        await RunRequestsAsync(transport).ConfigureAwait(false);
    }

    /// <summary>
    /// Read, dispatch and answer one frame; false once the loop must end — at
    /// end of stream, or once a shutdown's acknowledgement is flushed.
    /// </summary>
    /// Write and flush one response within <see cref="ResponseWriteBudget" />.
    private static async Task WriteResponseAsync(
        FramedTransport transport,
        Envelope response,
        CancellationToken ct
    )
    {
        using var bounded = CancellationTokenSource.CreateLinkedTokenSource(ct);
        bounded.CancelAfter(ResponseWriteBudget);
        var bytes = MessagePackSerializer.Serialize(response);
        await transport.WriteFrameAsync(bytes, bounded.Token).ConfigureAwait(false);
    }

    // Ping responder for [SIDECAR-HEALTH-ACTIVITY].
    private static Task<ByteResult> HandlePingAsync(byte[] _, CancellationToken ct)
    {
        return Task.FromResult(Serialized("pong"));
    }

    /// <summary>
    /// Acknowledge shutdown WITHOUT stopping anything: cancelling here would
    /// cancel the very write that carries the "ok" (GitHub #172). The loop
    /// stops once the acknowledgement is flushed ([SIDECAR-SHUTDOWN-ACK]).
    /// </summary>
    private Task<ByteResult> HandleShutdownAsync(byte[] _, CancellationToken ct)
    {
        var reply = Serialized("ok");
        _stopRequested = !reply.IsError;
        return Task.FromResult(reply);
    }

    /// <summary>
    /// A handler's answer, serialized for the wire. A value that cannot be
    /// serialized is that handler's failure, never an exception in the loop.
    /// </summary>
    protected static ByteResult Serialized<T>(T value)
    {
        try
        {
            var bytes = MessagePackSerializer.Serialize(value);
            return new ByteResult.Ok<byte[], string>(bytes);
        }
        catch (Exception ex)
        {
            return ByteResult.Failure(ex.Message);
        }
    }
}
