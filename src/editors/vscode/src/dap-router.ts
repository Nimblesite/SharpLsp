// VS Code/netcoredbg proxy — implements [DEBUG-ARCHITECTURE-ROUTER] proxying and [DEBUG-ADAPTER-GAPS] emulations; narrow collaborators own framing, stops, stacks, and each gap.
import type * as cp from 'node:child_process';
import * as vscode from 'vscode';
import { retarget } from './dap-exceptions';
import { withExceptionPolicy, type ExceptionPolicy } from './dap-exception-policy';
import { filterExceptionStop } from './dap-exception-stops';
import { ExceptionMessageRescuer } from './dap-exception-message';
import { isRecord, sourcePathOf, type DapMessage } from './dap-emulate';
import { isFSharpSource, withClrConditions } from './dap-fsharp-conditions';
import { BreakpointEmulator } from './dap-breakpoints';
import { AttachRetrier, type RetryHost } from './dap-attach';
import { EvaluateEmulator } from './dap-evaluate';
import { SessionReplayer, type ReplayHost } from './dap-replay';
import { GotoEmulator } from './dap-goto';
import { StepCoalescer, STEP_COMMANDS } from './dap-stepping';
import { StopJudge, type StopHost } from './dap-stops';
import { StackDelivery, type StackHost } from './dap-stack';
import { RequestCorrelator } from './dap-correlator';
import { enrichResponse, withEventCapabilities } from './dap-caps';
import { HandleNamespace } from './dap-namespace';
import { AdapterWire } from './dap-wire';
import { LaunchedDebuggee } from './dap-debuggee';
import {
  SHUTDOWN_DEADLINE_MS,
  ShutdownDeadline,
  UnansweredRequests,
  asksToStop,
} from './dap-shutdown';
import { StopFocusGate, type WorkbenchFocus } from './dap-stop-focus';
import { belongsToUserCode, carriesUserCode } from './dap-statement';
import { VariableExpander } from './dap-variables';
import { DapHotReload } from './dap-hot-reload';
import { rescuedThreads } from './dap-threads';
import { error, info, traceInfo } from './log';
import { getErrorMessage } from './utils';
import { err, ok, type Result } from './result';
import type { App } from './app.js';

/** The DAP dialect netcoredbg speaks; without it there is no DAP at all. */
export const INTERPRETER_ARGS: readonly string[] = ['--interpreter=vscode'];

/** True when a refusal names an HRESULT that describes the thread, not the step. */
function refusedWrongThread(message: DapMessage): boolean {
  const detail = typeof message.message === 'string' ? message.message : '';
  return WRONG_THREAD_HRESULTS.some((code) => detail.includes(code));
}

/**
 * The HRESULTs netcoredbg answers a step it will not perform on that thread.
 *
 * `0x80004005` is E_FAIL and `0x80131309` is CORDBG_E_BAD_THREAD_STATE; the
 * adapter uses them interchangeably for the same refusal, so both are matched.
 */
const WRONG_THREAD_HRESULTS: readonly string[] = ['0x80004005', '0x80131309'];

/**
 * How much of a DAP payload one trace line carries.
 *
 * The trace exists to answer "what did we send, and what came back". Four
 * different truncations, the widest at 100 characters, cut a `setBreakpoints`
 * off inside its `source.path` — so the one request whose payload is the whole
 * question logged everything except the breakpoints. One budget, wide enough to
 * carry an armed breakpoint list, and only ever paid under SHARPLSP_DAP_TRACE.
 */
const TRACE_PAYLOAD_CHARS = 600;

/**
 * A refusal the panel cannot show is a refusal the user cannot act on.
 *
 * netcoredbg answers some requests it cannot serve with `success: false` and an
 * EMPTY `message` — a `setVariable` addressed through `variablesReference: 0`,
 * which DAP defines as naming no container at all, is one. VS Code renders a
 * response's `message` and has nothing else to show, so the edit visibly fails
 * with no reason attached and the user is left guessing which of the name, the
 * value or the target was wrong. Naming the request is the least a client can
 * put in front of them.
 */
function withRefusalReason(message: DapMessage): DapMessage {
  if (message.type !== 'response' || message.success !== false) return message;
  if (typeof message.message === 'string' && message.message !== '') return message;
  const command = typeof message.command === 'string' ? message.command : 'request';
  return { ...message, message: `The debug adapter refused the ${command} request.` };
}

/**
 * Proxies DAP between VS Code and a netcoredbg child process, enriching and
 * emulating the messages the spec requires the router to serve.
 */
export class DapRouter
  extends vscode.Disposable
  implements vscode.DebugAdapter, ReplayHost, StopHost, StackHost
{
  /**
   * The ONLY options netcoredbg is spawned with, exposed so the contract is
   * observable rather than merely commented. No `cwd` and no `env` override is
   * imposed: the resolved adapter path inherits the extension host's working
   * directory and environment ([DEBUG-ADAPTER-NETCOREDBG], B59).
   */
  public readonly spawnOptions: cp.SpawnOptionsWithoutStdio = { stdio: 'pipe' };
  /** The argv netcoredbg is spawned with, before any attach arguments. */
  public readonly spawnArgs: readonly string[] = INTERPRETER_ARGS;
  private readonly emitter = new vscode.EventEmitter<vscode.DebugProtocolMessage>();
  /** The netcoredbg child process and the DAP framing on its stdio. */
  private readonly wire: AdapterWire;
  /** Set once the child is gone, so a late frame never reaches a dead session. */
  private closed = false;
  /** True while a respawn replays the handshake; stale events are swallowed. */
  private transitioning = false;
  /** True once VS Code finished its breakpoint/configuration sequence. */
  private clientConfigured = false;
  /** True once netcoredbg ANSWERED `configurationDone`; the request is not it. */
  private configurationAnswered = false;
  /** Breakpoint ids netcoredbg answered as PENDING, still awaiting their bind. */
  private readonly unverified = new Set<number>();
  /** Resolver for {@link whenArmed}; cleared once it has fired. */
  private resolveArmed: (() => void) | undefined;
  private readonly armed = new Promise<void>((resolve) => {
    this.resolveArmed = resolve;
  });
  /**
   * Set once the debuggee is gone, so `threads` can be answered honestly.
   *
   * netcoredbg fails that request with `0x80004005` after exit rather than
   * reporting an empty list, and VS Code polls it while tearing a session
   * down — so the raw error surfaced on essentially every run.
   */
  private debuggeeExited = false;
  /** seq -> arguments, correlating `setBreakpoints` requests with responses. */
  private readonly pendingBreakpointArgs = new Map<number, Record<string, unknown>>();
  /** seq -> arguments, correlating client `stackTrace` requests with responses. */
  private readonly pendingStackArgs = new Map<number, Record<string, unknown>>();
  /** The router's own requests, and the sequence space they are issued in. */
  private readonly correlator: RequestCorrelator;
  /** DAP requests that need retrying or logical response expansion. */
  private readonly attaches: AttachRetrier;
  private readonly evaluations: EvaluateEmulator;
  /** Rescues `exceptionInfo` replies that carry no message ([DEBUG-ADAPTER-GAPS]). */
  private readonly exceptionMessages: ExceptionMessageRescuer;
  private readonly variables: VariableExpander;
  private readonly hotReload: DapHotReload;
  /**
   * The thread the adapter last announced stopped, and the only one it will
   * step. netcoredbg keeps ONE current thread; a step aimed anywhere else is
   * refused outright ([DEBUG-ADAPTER-GAPS]).
   */
  private stoppedThread: number | undefined;

  /** True once the child itself sent the DAP `terminated` event. */
  private childAnnouncedTerminated = false;
  private justMyCode = true;
  private exceptionPolicy: ExceptionPolicy | undefined;
  private launchRoot: string | undefined;
  /** Run-to-cursor emulation ([DEBUG-FEATURES-STEPPING], P2). */
  private readonly goto: GotoEmulator;
  /** Same-line step coalescing ([DEBUG-FEATURES-STEPPING], P1). */
  private readonly stepper: StepCoalescer;
  /** Session-scoped handle namespacing ([DEBUG-FEATURES-MULTIPROCESS]). */
  private readonly handles: HandleNamespace;
  /** The debuggee the adapter launched, ended here only if the adapter dies first. */
  private readonly debuggee: LaunchedDebuggee;
  /** The end a stop request is owed; fires when the adapter wedges instead. */
  private readonly shutdown: ShutdownDeadline;
  /** Stop requests the adapter has not answered; settled if it dies first. */
  private readonly unanswered = new UnansweredRequests();
  /** Keeps a stop request back while VS Code is still focusing the last stop. */
  private readonly stopFocus: StopFocusGate;
  /** True once the session is being torn down; nothing may fire or write. */
  private disposed = false;
  /** The child's latest advertised capabilities, from `capabilities` events. */
  private latestChildCaps: Record<string, unknown> = {};
  private readonly breakpoints = new BreakpointEmulator();
  private readonly replayer: SessionReplayer;
  /** Whether one `stopped` event ever reaches the user, and how. */
  private readonly stops: StopJudge;
  /** `stackTrace` enrichment and windowing. */
  private readonly stacks: StackDelivery;
  public readonly onDidSendMessage: vscode.Event<vscode.DebugProtocolMessage> = this.emitter.event;
  /** Spawn the router, returning synchronous process failures to its caller. */
  public static start(app: App, adapterPath: string, focus?: WorkbenchFocus): Result<DapRouter> {
    try {
      return ok(new DapRouter(app, adapterPath, SHUTDOWN_DEADLINE_MS, focus));
    } catch (cause) {
      return err(getErrorMessage(cause));
    }
  }
  constructor(
    private readonly app: App,
    public readonly adapterPath: string,
    shutdownDeadlineMs: number = SHUTDOWN_DEADLINE_MS,
    focus?: WorkbenchFocus,
  ) {
    // A real vscode.Disposable, as DebugAdapterInlineImplementation expects;
    // `dispose()` below overrides the base and owns the teardown.
    super(() => undefined);
    this.handles = new HandleNamespace(app);
    this.debuggee = new LaunchedDebuggee(app);
    this.shutdown = new ShutdownDeadline(shutdownDeadlineMs, () => {
      this.onShutdownWedged();
    });
    this.stopFocus = new StopFocusGate(focus, (message) => {
      this.handleMessage(message);
    });
    this.correlator = new RequestCorrelator((message) => {
      this.write(message);
    });
    const retryHost: RetryHost = {
      request: async (command, args) => await this.request(command, args),
      deliver: (message) => {
        this.emit(this.handles.translateResponseBody(message));
      },
      isClosed: () => this.closed || this.disposed,
    };
    this.attaches = new AttachRetrier(retryHost);
    this.evaluations = new EvaluateEmulator(retryHost);
    this.exceptionMessages = new ExceptionMessageRescuer(app, retryHost);
    this.variables = new VariableExpander(retryHost);
    this.hotReload = new DapHotReload(app, this);
    this.wire = this.startWire(adapterPath);
    this.replayer = new SessionReplayer(app, this);
    this.goto = new GotoEmulator(this, (path) => this.replayer.breakpointArgumentsFor(path));
    this.stacks = new StackDelivery(app, this, this.handles);
    this.stops = new StopJudge(app, this, this.breakpoints, this.goto, this.handles, this.stacks);
    this.stepper = new StepCoalescer({
      request: async (command, args) => await this.request(command, args),
      forward: (outbound) => {
        this.write(this.handles.translateRequestArguments(retarget(outbound)));
      },
      deliverStop: (stop, origin) => {
        this.stops.deliverStop(stop, origin);
      },
      carriesCode: async (location) =>
        await carriesUserCode(app, location, this.justMyCode, this.launchRoot),
      belongsToUser: (location) => belongsToUserCode(location, this.launchRoot),
    });
  }
  /** Spawn netcoredbg, routing its frames and its death back into the router. */
  private startWire(adapterPath: string): AdapterWire {
    return new AdapterWire(this.app, adapterPath, this.spawnArgs, this.spawnOptions, {
      onFrame: (frame) => {
        this.routeChildMessage(frame);
      },
      onGone: (why) => {
        this.onChildGone(why);
      },
      onUndeliverable: (frame) => {
        this.answerUndeliverable(frame);
      },
      announcedTerminated: () => this.childAnnouncedTerminated,
      isClosed: () => this.closed,
      isDisposed: () => this.disposed,
    });
  }

  /**
   * The netcoredbg child is gone, or its wire is corrupt beyond repair.
   *
   * VS Code believes a session is still running, so nothing may be left
   * hanging: every request the router issued in its own name is settled with
   * a failure response, the user is told why on the debug console, and the
   * session is terminated — unless the child already announced `terminated`
   * itself (the clean path) or VS Code is disposing the router, in which case
   * `why` is undefined and only the settlement happens.
   */
  private onChildGone(why: string | undefined): void {
    // ONCE. A failed spawn emits `error` AND then `exit`, and a crash emits
    // `exit` after the parser has already given up on a corrupt frame — so
    // without this guard VS Code received two `terminated` events and two
    // console lines for one death, and the second `terminated` lands after the
    // session is already gone.
    if (this.closed) return;
    this.replayer.cancelTerminalLaunch();
    this.closed = true;
    this.shutdown.cancel();
    this.correlator.failAll(why ?? 'exited');
    this.unanswered.settle((message) => {
      this.respondTo(message, asksToStop(message), {});
    });
    if (why === undefined || this.disposed) return;
    this.debuggee.endOrphan();
    error(this.app, `netcoredbg ${why}; ending the debug session.`);
    this.fire({
      type: 'event',
      event: 'output',
      body: {
        category: 'stderr',
        output: `SharpLsp: netcoredbg ${why}. Ending the debug session.\n`,
      },
    });
    if (this.endsSessionOnce('terminated')) {
      this.fire({ type: 'event', event: 'terminated', body: {} });
    }
  }

  /**
   * The adapter was asked to stop, answered, and then never ended the session.
   *
   * It is alive, so `onChildGone` has not run and will not: the wire abandons
   * it — SIGTERM now, SIGKILL if it lingers, because an adapter that ignores
   * a stop request may ignore a signal too — and the session is then ended
   * by the same path a dead adapter takes: the debuggee reaped, the user
   * told, `terminated` fired once. Without this the session stays in the
   * debug toolbar with no way to close it (#260).
   */
  private onShutdownWedged(): void {
    if (this.closed || this.disposed) return;
    this.wire.abandon();
    this.onChildGone('stopped answering the request to stop');
  }

  /**
   * Settle a request the adapter can no longer hear.
   *
   * Only a REQUEST needs settling — an event or a response expects no reply, so
   * dropping one costs nothing. `disconnect` succeeds because an adapter that
   * is gone IS the disconnected state, and refusing it would leave the session
   * in the debug toolbar with no way to close it.
   */
  private answerUndeliverable(message: DapMessage): void {
    if (message.type !== 'request') return;
    const command = typeof message.command === 'string' ? message.command : '';
    this.respondTo(message, command === 'disconnect', {});
  }

  /** VS Code -> netcoredbg, with the router's intercepts. */
  public handleMessage(message: vscode.DebugProtocolMessage): void {
    if (!isRecord(message)) return;
    if (process.env.SHARPLSP_DAP_TRACE === '1') {
      traceInfo(
        this.app,
        `[dap->] ${String(message.command ?? message.type)} ${JSON.stringify(message.arguments ?? message.body ?? {}).slice(0, TRACE_PAYLOAD_CHARS)}`,
      );
    }
    if (this.stopFocus.holds(message)) return;
    if (message.type === 'response') {
      this.onClientResponse(message);
      return;
    }
    const command = typeof message.command === 'string' ? message.command : '';
    const args = isRecord(message.arguments) ? message.arguments : undefined;
    // Armed BEFORE the pending-terminal cancel: that path can end the session
    // itself, and its `terminated` disarms the deadline. Returning early
    // without arming would leave a stop it failed to finish owing nothing.
    this.shutdown.armFor(message);
    if (this.cancelPendingTerminal(message, command)) return;
    this.unanswered.expect(message);
    const breakpointPath = command === 'setBreakpoints' ? sourcePathOf(args ?? {}) : undefined;
    // An F# condition is spelled in F#; netcoredbg only evaluates C#. Translate
    // BEFORE anything records the message, so the replayer re-arms the same
    // translated breakpoint and the pending-args map holds what was sent.
    const msg: DapMessage =
      breakpointPath !== undefined && isFSharpSource(breakpointPath)
        ? withClrConditions(message)
        : message;
    if (command === 'launch' || command === 'attach') this.rememberLaunchOptions(args);
    this.replayer.observe(msg, breakpointPath);
    if (command === 'setFunctionBreakpoints') this.breakpoints.recordFunctions(args);
    if (command === 'launch' && this.replayer.wantsTerminal()) {
      this.replayer.startTerminalLaunch();
      return;
    }
    const sentArgs = isRecord(msg.arguments) ? msg.arguments : undefined;
    if (this.interceptCommand(msg, command, sentArgs, breakpointPath)) return;
    if (this.transitioning && this.replayer.isConfiguration(command)) return;
    if (STEP_COMMANDS.includes(command)) {
      this.stepper.begin(msg, command, Number(args?.threadId ?? 0));
      return;
    }
    this.unanswered.owe(msg);
    this.write(this.handles.translateRequestArguments(retarget(msg)));
  }

  /** [DEBUG-FEATURES-LAUNCH-OUTPUT]: Stop can arrive before runInTerminal answers. */
  private cancelPendingTerminal(message: DapMessage, command: string): boolean {
    if (command !== 'terminate' && command !== 'disconnect') return false;
    if (!this.replayer.cancelTerminalLaunch()) return false;
    // No debuggee has reached netcoredbg yet. Its terminate is a no-op, so
    // retire the empty adapter and end the launch that WE own, exactly once.
    this.wire.dispose();
    this.onChildGone(undefined);
    this.respondTo(message, true, {});
    if (this.endsSessionOnce('terminated'))
      this.fire({ type: 'event', event: 'terminated', body: {} });
    return true;
  }

  /**
   * Observe or answer one client request.
   *
   * Returns true when the router SERVED the request itself and nothing may be
   * forwarded to the adapter; false when the adapter still owns the answer,
   * with any bookkeeping the router needed already recorded.
   */
  private interceptCommand(
    message: DapMessage,
    command: string,
    args: Record<string, unknown> | undefined,
    breakpointPath: string | undefined,
  ): boolean {
    switch (command) {
      case 'setBreakpoints': {
        this.pendingBreakpointArgs.set(this.seqOf(message), args ?? {});
        if (breakpointPath !== undefined) this.breakpoints.reset();
        return false;
      }
      case 'stackTrace':
        this.pendingStackArgs.set(this.seqOf(message), args ?? {});
        return false;
      case 'configurationDone':
        this.clientConfigured = true;
        return false;
      case 'threads':
        // DAP defines no failure case for `threads`: the honest answer to
        // "which threads are there" once the debuggee is gone is none, and an
        // empty list is exactly what the schema expects. netcoredbg instead
        // fails the request, and because VS Code polls `threads` during
        // teardown that error reached the client as a session error on every
        // run. Only answered locally AFTER exit — while the debuggee lives, a
        // failure is real and must reach the client untouched.
        if (!this.debuggeeExited) return false;
        this.respondTo(message, true, { threads: [] });
        return true;
      case 'restart':
        this.onRestart();
        this.respondTo(message, true, {});
        return true;
      case 'gotoTargets':
        this.goto.onGotoTargets(message);
        return true;
      case 'goto':
        // Run-to-cursor resumes the debuggee, so any step in flight is over.
        this.stepper.reset();
        this.goto.onGoto(message);
        return true;
      case 'launch':
        // A fresh debuggee is starting; any previous end is history.
        this.armSession();
        this.rememberLaunchOptions(args);
        if (args !== undefined) this.stacks.onLaunch(args);
        this.hotReload.prepareLaunch(args);
        return false;
      case 'attach':
        this.armSession();
        this.rememberLaunchOptions(args);
        this.attaches.start(message, args ?? {});
        return true;
      case 'evaluate': {
        const translated = this.handles.translateRequestArguments(message);
        const retryArgs = isRecord(translated.arguments) ? translated.arguments : {};
        this.evaluations.start(message, retryArgs);
        return true;
      }
      case 'scopes': {
        if (this.stacks.serveScopes(message)) return true;
        const translated = this.handles.translateRequestArguments(message);
        this.variables.startScopes(
          message,
          isRecord(translated.arguments) ? translated.arguments : {},
        );
        return true;
      }
      case 'variables': {
        const translated = this.handles.translateRequestArguments(message);
        this.variables.start(message, isRecord(translated.arguments) ? translated.arguments : {});
        return true;
      }
      case 'continue':
      case 'pause':
        // Resuming the debuggee ends any step in flight: the stop that follows
        // is the user's new gesture, never the old one's second sequence point.
        this.stepper.reset();
        return false;
      case 'disconnect':
        // Attach semantics live in dap-attach.ts: an ATTACH session detaches
        // instead of killing the debuggee ([DEBUG-FEATURES-LAUNCH] attach rows).
        this.write(this.attaches.rewriteDisconnect(message));
        return true;
      default:
        return false;
    }
  }
  public override dispose(): void {
    // Kill the child BEFORE disposing the emitter: netcoredbg can have output
    // frames still in flight, and firing into a disposed EventEmitter throws,
    // which takes the whole extension host down with it.
    this.disposed = true;
    this.replayer.cancelTerminalLaunch();
    this.shutdown.cancel();
    this.stopFocus.dispose();
    this.hotReload.dispose();
    // An adapter signalled away while it still held a debuggee never ends it:
    // the debuggee stays suspended under a debugger that is gone, so the job
    // is the router's now, exactly as when the adapter dies on its own.
    const alive = this.wire.dispose();
    // VS Code's stopSession reached the adapter: a session the workbench keeps
    // after this line was ended here, and lost there (#675).
    info(
      this.app,
      `DapRouter disposed by VS Code; netcoredbg ${alive ? 'still running' : 'already gone'}`,
    );
    if (alive) this.debuggee.endOrphan();
    this.emitter.dispose();
  }

  /** A response from VS Code can only answer a reverse request we issued. */
  private onClientResponse(message: DapMessage): void {
    const requestSeq = Number(message.request_seq ?? -1);
    if (this.replayer.isOurReverseResponse(requestSeq)) {
      this.replayer.onTerminalResponse(message);
      return;
    }
    this.write(message);
  }
  /** Track `justMyCode` off the launch/attach request that carries it. */
  private rememberLaunchOptions(args: Record<string, unknown> | undefined): void {
    if (args === undefined) return;
    this.exceptionPolicy = isRecord(args.exceptionPolicy) ? args.exceptionPolicy : undefined;
    this.stacks.setExceptionBoundary(this.exceptionPolicy?.external_code === 'user-boundary');
    if (typeof args.cwd === 'string') this.launchRoot = args.cwd;
    if (typeof args.justMyCode === 'boolean') {
      this.justMyCode = args.justMyCode;
      this.stacks.setJustMyCode(args.justMyCode);
    }
  }
  /** Serialise one message to the child using DAP's framing. */
  public write(message: DapMessage): void {
    if (this.closed) {
      this.answerUndeliverable(message);
      return;
    }
    this.wire.write(withExceptionPolicy(retarget(message), this.exceptionPolicy));
  }
  /** Send a request in the router's own name and await its response. */
  public async request(command: string, args: Record<string, unknown>): Promise<DapMessage> {
    return await this.correlator.request(command, args);
  }
  /** Emit one message towards VS Code, filling in missing sequence numbers. */
  public fire(message: Record<string, unknown> & { seq?: unknown }): void {
    if (this.disposed) return;
    const seq = typeof message.seq === 'number' ? message.seq : this.correlator.nextSequence();
    this.emitOutbound({ ...message, seq });
  }

  /** Emit one message towards VS Code exactly as the adapter framed it. */
  public emit(message: DapMessage): void {
    this.emitOutbound(message);
  }

  /**
   * The ONE door out to VS Code.
   *
   * `fire` used to reach the emitter directly, so everything the router
   * synthesizes or forwards asynchronously — a located stop, a synthesized
   * `terminated`, an emulated output event — left without passing the trace or
   * the refusal-reason rule. A trace that claims to show what the client
   * received while silently omitting half of it is worse than no trace: it
   * reads as proof that a message was never sent.
   */
  private emitOutbound(message: DapMessage): void {
    const outbound = withRefusalReason(message);
    this.unanswered.observe(outbound);
    if (process.env.SHARPLSP_DAP_TRACE === '1') {
      traceInfo(
        this.app,
        `[dap=>] ${String(outbound.command ?? outbound.event ?? outbound.type)} seq=${String(outbound.seq)} rs=${String(outbound.request_seq)} ok=${String(outbound.success)} msg=${JSON.stringify(outbound.message ?? '')} ${JSON.stringify(outbound.body ?? {}).slice(0, TRACE_PAYLOAD_CHARS)}`,
      );
    }
    this.emitter.fire(outbound);
    this.stopFocus.observe(outbound);
  }

  /** Respond to a client request on the router's behalf. */
  public respondTo(message: DapMessage, success: boolean, body: unknown): void {
    this.fire({
      type: 'response',
      request_seq: this.seqOf(message),
      command: message.command,
      success,
      body,
    });
  }

  /** netcoredbg -> VS Code, with the router's enrichments and emulations. */
  private routeChildMessage(message: DapMessage): void {
    if (this.disposed) return;
    this.debuggee.observe(message);
    this.shutdown.observe(message);
    this.replayer.observeChild(message);
    if (process.env.SHARPLSP_DAP_TRACE === '1') {
      traceInfo(
        this.app,
        `[dap<-] ${String(message.command ?? message.event ?? message.type)} seq=${String(message.seq)} rs=${String(message.request_seq)} ok=${String(message.success)} msg=${JSON.stringify(message.message ?? '')} ${JSON.stringify(message.body ?? {}).slice(0, TRACE_PAYLOAD_CHARS)}`,
      );
    }
    if (message.type === 'response') {
      this.onChildResponse(message);
      return;
    }
    if (message.type === 'event') {
      this.onChildEvent(message);
      return;
    }
    this.emit(message);
  }

  /** A response from netcoredbg: settle ours, or enrich and forward theirs. */
  private onChildResponse(message: DapMessage): void {
    const requestSeq = Number(message.request_seq ?? -1);
    if (this.correlator.settle(requestSeq, message)) return;
    if (this.replayer.swallowResponse(requestSeq)) return;
    if (message.command === 'initialize' && this.clientConfigured) return;
    if (message.command === 'setBreakpoints') {
      this.breakpoints.record(this.pendingBreakpointArgs.get(requestSeq), message.body);
      this.pendingBreakpointArgs.delete(requestSeq);
      this.noteBreakpointBinds(message.body);
    }
    if (this.replayer.retriesColdStart(message)) {
      info(
        this.app,
        'netcoredbg missed the runtime startup wait; launching again with a fresh adapter',
      );
      this.onRestart();
      return;
    }
    if (message.command === 'configurationDone') {
      this.configurationAnswered = true;
      this.announceWhenArmed();
    }
    if (message.command === 'stackTrace') {
      // Frame display names feed the synthesized Statics scope
      // ([DEBUG-FEATURES-VARIABLES] "Static fields | variables | P1").
      this.variables.observeStackTrace(message);
      // Only a SUCCESSFUL read describes a stack. The correlator resolves a
      // failed response rather than rejecting, so handing one to StackDelivery
      // would present a refusal as "this thread has no frames" and send it into
      // the empty-stack recovery. A refusal is the client's to see.
      if (message.success === false) {
        this.pendingStackArgs.delete(requestSeq);
        this.emit(this.handles.translateResponseBody(message));
        return;
      }
      this.stacks.deliver(message, this.pendingStackArgs.get(requestSeq));
      this.pendingStackArgs.delete(requestSeq);
      return;
    }
    if (this.retriedOnStoppedThread(message) || rescuedThreads(this, message)) return;
    if (this.exceptionMessages.rescue(message, this.stoppedThread)) return;
    this.emit(this.handles.translateResponseBody(enrichResponse(message, this.latestChildCaps)));
  }

  /**
   * Re-issue a refused step against the thread the adapter actually stopped.
   *
   * The workbench steps `viewModel.focusedThread`, and it focuses the stopped
   * thread only once `fetchCallStack()` has resolved. A step made before that
   * -- pressing F10 the instant a breakpoint hits -- is dispatched at
   * `getAllThreads()[0]` instead, which in a test host is a runtime or
   * thread-pool thread that never stopped. netcoredbg keeps ONE current thread
   * and refuses the rest, so the user's gesture surfaces as a raw HRESULT.
   *
   * A refusal is rescued, never pre-empted: a step the adapter performs is
   * forwarded untouched, so a user who deliberately selected another stopped
   * thread is unaffected. E_FAIL means no step happened, so re-issuing cannot
   * double-step. Same shape as the `0x80070057` attach retry next door.
   * Implements [DEBUG-ADAPTER-GAPS] for the stepping rows.
   */
  private retriedOnStoppedThread(message: DapMessage): boolean {
    const command = typeof message.command === 'string' ? message.command : '';
    const threadId = this.stoppedThread;
    if (message.success !== false || !STEP_COMMANDS.includes(command)) return false;
    if (threadId === undefined || !refusedWrongThread(message)) return false;
    const seq = Number(message.request_seq ?? -1);
    void this.request(command, { threadId }).then((retry) => {
      this.emit({ ...retry, request_seq: seq, command });
    });
    return true;
  }
  /** Apply exception ownership before exposing any paused UI or hot-reload state. */
  private async deliverExceptionStop(message: DapMessage): Promise<void> {
    const visible = await filterExceptionStop(
      {
        request: async (command, args) => await this.request(command, args),
        resume: async (threadId) => await this.stepper.resumeIgnoredException(threadId),
        belongsToUser: (location) => belongsToUserCode(location, this.launchRoot),
      },
      message,
      this.exceptionPolicy?.just_my_code ?? this.justMyCode,
    );
    if (visible === undefined || this.disposed || this.transitioning) return;
    this.deliverStopped(visible);
  }

  /** Preserve synchronous delivery for stops that need no exception probe. */
  private deliverStopped(message: DapMessage): void {
    this.hotReload.onStopped(message, () => {
      if (!this.stops.onStopped(message)) this.emit(message);
    });
  }

  /** Events that carry emulation state, not just data. */
  private onChildEvent(message: DapMessage): void {
    const name = typeof message.event === 'string' ? message.event : '';
    this.traceEvent(name, message);
    switch (name) {
      case 'stopped':
        this.onStopped(message);
        return;
      case 'initialized':
        if (this.onInitialized()) return;
        break;
      case 'exited':
      case 'terminated':
        if (!this.onEnded(name)) return;
        break;
      case 'breakpoint':
        this.onBreakpointEvent(message);
        return;
      case 'capabilities':
        this.rememberChildCapabilities(message);
        return;
      default:
        break;
    }
    this.emit(message);
  }

  /** Stop/continue transitions always trace; every event traces under SHARPLSP_DAP_TRACE=1. */
  private traceEvent(name: string, message: DapMessage): void {
    const payload = JSON.stringify(message.body ?? {}).slice(0, TRACE_PAYLOAD_CHARS);
    if (['stopped', 'continued'].includes(name)) traceInfo(this.app, `[stop] ${name} ${payload}`);
    if (process.env.SHARPLSP_DAP_TRACE === '1')
      traceInfo(this.app, `[dap<-event] ${name} ${payload}`);
  }

  /** A stop: remember the thread, then let the stack, attach and exception layers judge it. */
  private onStopped(message: DapMessage): void {
    const stoppedBody = isRecord(message.body) ? message.body : {};
    const stoppedThread = Number(stoppedBody.threadId ?? Number.NaN);
    if (Number.isInteger(stoppedThread)) this.stoppedThread = stoppedThread;
    if (this.stacks.interceptStop(message)) return;
    // A VSTest host's own attach break is resumed, never surfaced
    // ([DEBUG-FEATURES-TESTS]); dap-attach.ts owns that judgement.
    if (this.attaches.absorbTestHostBreak(message)) return;
    if (stoppedBody.reason === 'exception') void this.deliverExceptionStop(message);
    else this.deliverStopped(message);
  }

  /** `initialized` after a respawn or a configured client replays state; true when swallowed. */
  private onInitialized(): boolean {
    const replacing = this.transitioning;
    this.transitioning = false;
    if (!replacing && !this.clientConfigured) return false;
    void this.breakpoints.replayFunctions(this, (message) => {
      error(this.app, message);
    });
    this.replayer.replayConfiguration();
    return true;
  }

  /**
   * Whether an `exited`/`terminated` event is the session really ending. A
   * respawn's teardown noise is not, and must not be RECORDED as one: the
   * adapter being killed for a restart announces an end that is swallowed
   * here, and a guard that counted it would leave the replacement debuggee
   * unable to announce its own.
   */
  private onEnded(name: 'exited' | 'terminated'): boolean {
    if (this.transitioning) return false;
    return this.endsSessionOnce(name);
  }

  /** Keep breakpoint EVENT ids in the session-scoped space the setBreakpoints responses promised. */
  private onBreakpointEvent(message: DapMessage): void {
    const body = isRecord(message.body) ? message.body : {};
    this.noteBreakpointBind(body.breakpoint);
    // The emulator indexes by the line the adapter BOUND, and a lazily bound
    // breakpoint only learns it here ([DEBUG-FEATURES-BREAKPOINTS-VERIFY]).
    this.breakpoints.rebind(body.breakpoint);
    this.announceWhenArmed();
    this.emit(this.handles.translateEvent(message));
  }

  /**
   * Remember and forward one `capabilities` event.
   *
   * netcoredbg puts some flags (e.g. `supportsDisassembleRequest`) only in
   * this event, never in the initialize response — remember them so the
   * initialize merge serves the union, then forward the merged event.
   */
  private rememberChildCapabilities(message: DapMessage): void {
    const body = isRecord(message.body) ? message.body : {};
    const advertised = isRecord(body.capabilities) ? body.capabilities : {};
    this.latestChildCaps = { ...this.latestChildCaps, ...advertised };
    this.emit(withEventCapabilities(message));
  }
  /**
   * Record an end-of-session announcement, and report whether it is the FIRST.
   *
   * DAP lets an adapter announce the end more than once and netcoredbg does:
   * once when the debuggee exits, again when the client disconnects in reply.
   * A session ends once, so only the first announcement of each kind reaches
   * VS Code - a repeat is a duplicate of an event the client already acted on.
   * `launch`, `attach` and `onRestart` re-arm both flags, so a respawned
   * session can announce its own end.
   */
  private endsSessionOnce(name: 'exited' | 'terminated'): boolean {
    if (name === 'terminated') {
      if (this.childAnnouncedTerminated) return false;
      this.childAnnouncedTerminated = true;
      this.debuggeeExited = true;
      return true;
    }
    if (this.debuggeeExited) return false;
    this.debuggeeExited = true;
    return true;
  }

  /** Re-arm the end-of-session guards for a debuggee that is about to start. */
  private armSession(): void {
    this.debuggeeExited = false;
    this.childAnnouncedTerminated = false;
    this.debuggee.forget();
    // A stop the PREVIOUS adapter was owed is not owed by this one. A restart
    // retires that adapter as `replaced`, whose death is ordered rather than
    // reported, so `onChildGone` — the only other place the debt is settled —
    // never runs for it. Left armed, the deadline fired 15s after a Stop the
    // user had already given up on, killing the healthy session Restart began.
    this.shutdown.cancel();
  }

  /** Restart: respawn through the replayer and swallow the teardown noise. */
  private onRestart(): void {
    this.transitioning = true;
    // The NEXT debuggee has not exited. Leaving this set would make the
    // restarted session answer `threads` with an empty list forever, and leave
    // it unable to announce its own termination.
    this.armSession();
    this.breakpoints.reset();
    this.stepper.reset();
    this.replayer.restart();
  }
  /** Swap the child process for a respawn, clearing stale transport state. */
  public respawn(attachArgs: readonly string[], onReady?: () => void): void {
    if (this.disposed || this.closed) return;
    this.transitioning = true;
    this.wire.respawn(attachArgs, this.attaches.farewell(this.correlator.nextSequence()), onReady);
  }
  /** The seq of a recorded client message. */
  public seqOf(message: DapMessage): number {
    return Number(message.seq ?? -1);
  }

  /**
   * Settles once the session is ARMED: `configurationDone` has been ANSWERED
   * and every breakpoint the adapter accepted has bound.
   *
   * `vscode.debug.startDebugging` resolves as soon as the session exists, which
   * is several DAP round trips before it can run anything: the breakpoints are
   * still being sent and `configurationDone` has not been issued. A caller that
   * treats "started" as "ready" hands the user a session that is not listening
   * yet — the Debug press that ends in silence (issue #233).
   *
   * Neither is the `configurationDone` REQUEST the moment: netcoredbg answers it
   * dozens of milliseconds later and only finishes the attach as it does, and a
   * breakpoint armed before its module is loaded comes back `verified: false`
   * and binds later through a `breakpoint` event
   * ([DEBUG-FEATURES-BREAKPOINTS-VERIFY]). A VSTEST host attached under
   * `VSTEST_HOST_DEBUG` has not loaded the test assembly yet, so EVERY
   * breakpoint in the user's own test starts out pending there — reporting the
   * attach settled before they bind is reporting it before the debugger can stop
   * anywhere. This is the signal that says otherwise, and it is the router's to
   * give because the router is the adapter the workbench is configuring.
   */
  public async whenArmed(): Promise<void> {
    await this.armed;
  }

  /**
   * Note one breakpoint's bind state, from a response entry or an event body.
   *
   * netcoredbg reports the SAME shape in both: `{id, verified, ...}`. A pending
   * one gates {@link whenArmed} until the module carrying its line is loaded.
   */
  private noteBreakpointBind(entry: unknown): void {
    if (!isRecord(entry)) return;
    const id = Number(entry.id ?? Number.NaN);
    if (!Number.isInteger(id)) return;
    if (entry.verified === true) this.unverified.delete(id);
    else this.unverified.add(id);
  }

  /** Note every breakpoint in one `setBreakpoints` response body. */
  private noteBreakpointBinds(body: unknown): void {
    const list = isRecord(body) && Array.isArray(body.breakpoints) ? body.breakpoints : [];
    for (const entry of list) this.noteBreakpointBind(entry);
  }

  /** Release everything awaiting {@link whenArmed}, once. Idempotent. */
  private announceWhenArmed(): void {
    if (!this.configurationAnswered || this.unverified.size > 0) return;
    const resolve = this.resolveArmed;
    this.resolveArmed = undefined;
    resolve?.();
  }

  /** True while a respawn replays the handshake; stale stops are swallowed. */
  public isTransitioning(): boolean {
    return this.transitioning;
  }

  /** Offer a stop to the step coalescer; true when it took ownership of it. */
  public coalesceStep(message: DapMessage, threadId: number, reason: string): boolean {
    if (this.stepper.onStopped(message, threadId, reason)) return true;
    // The bound location, not the reason string, decides the kind ([DEBUG-GAPS]).
    return this.breakpoints.routeFunctionEntry(reason, threadId, this, {
      elide: () => this.stepper.elideFunctionEntry(message, threadId),
      deliver: () => {
        this.stops.deliverStop(message);
      },
    });
  }
}
