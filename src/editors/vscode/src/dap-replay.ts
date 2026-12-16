// The respawn half of the router's Phase-4 emulation: `restart` and terminal
// launches both replace the netcoredbg child, and both must then replay the
// recorded handshake so the new child serves the SAME session.
//
// Implements [DEBUG-FEATURES-LAUNCH] ("a restart is a fresh launch of the same
// config") and [DEBUG-FEATURES-LAUNCH-OUTPUT] row `integratedTerminal`
// ([DEBUG-ADAPTER-GAPS]: netcoredbg never issues the `runInTerminal` reverse
// request and cannot attach mid-session, so the router hosts the debuggee via
// the client and attaches a fresh adapter to it with `--attach`).
import type { DapMessage, RouterChannel } from './dap-emulate';
import { isRecord } from './dap-emulate';
import { signalPid } from './child-signal';
import { info } from './log';
import type { App } from './app.js';

/**
 * The DAP `runInTerminal` kind each `console` value names.
 * [DEBUG-FEATURES-LAUNCH-OUTPUT] routes `integratedTerminal` to VS Code's own
 * terminal and `externalTerminal` to an OS terminal window; every other value
 * is adapter-hosted and asks the client for no terminal at all.
 */
const TERMINAL_KINDS: ReadonlyMap<string, 'integrated' | 'external'> = new Map([
  ['integratedTerminal', 'integrated'],
  ['externalTerminal', 'external'],
]);
const CONFIGURATION_COMMANDS: ReadonlySet<string> = new Set([
  'setBreakpoints',
  'setFunctionBreakpoints',
  'setExceptionBreakpoints',
  'configurationDone',
]);

/** What the replayer needs from its owning router. */
export interface ReplayHost extends RouterChannel {
  /** Write one message to the live child (DAP framing applied by the host). */
  write(message: DapMessage): void;
  /** Swap the child process; `attachArgs` are extra CLI arguments. */
  respawn(attachArgs: readonly string[], onReady?: () => void): void;
  /** The seq of a recorded client message, for response correlation. */
  seqOf(message: DapMessage): number;
}

/**
 * Records the client's configuration sequence and replays it after a respawn.
 *
 * The client's original requests were already answered, so replayed responses
 * are registered for swallowing rather than forwarded — VS Code's protocol
 * client would drop them anyway, but silently and after a warning.
 */
export class SessionReplayer {
  private initializeMessage?: DapMessage;
  private launchMessage?: DapMessage;
  private readonly breakpointRequests = new Map<string, DapMessage>();
  private functionBreakpointsMessage?: DapMessage;
  private exceptionMessage?: DapMessage;
  private configurationDoneMessage?: DapMessage;
  private readonly pendingConfiguration = new Set<number>();

  /** Configuration arriving during replacement is replayed once after initialized. */
  public isConfiguration(command: string): boolean {
    return CONFIGURATION_COMMANDS.has(command);
  }

  /** The terminal-hosted program to announce once its runtime is up. */
  private terminalDebuggee: number | undefined;

  /** Set once a launch that missed its startup wait was made again. */
  private coldStartRetried = false;

  /** Set once the adapter announced the debuggee's process. */
  private processStarted = false;

  constructor(
    private readonly app: App,
    private readonly host: ReplayHost,
  ) {}

  /** The launch/attach request, for terminal routing decisions. */
  public launch(): DapMessage | undefined {
    return this.launchMessage;
  }

  /** Observe one client request travelling towards the adapter. */
  public observe(message: DapMessage, breakpointPath: string | undefined): void {
    const command = typeof message.command === 'string' ? message.command : '';
    if (this.isConfiguration(command)) this.pendingConfiguration.add(this.host.seqOf(message));
    if (command === 'initialize') {
      this.initializeMessage = message;
    } else if (command === 'launch' || command === 'attach') {
      this.launchMessage = message;
    } else if (command === 'setBreakpoints' && breakpointPath !== undefined) {
      this.breakpointRequests.set(breakpointPath, message);
    } else if (command === 'setFunctionBreakpoints') {
      this.functionBreakpointsMessage = message;
    } else if (command === 'setExceptionBreakpoints') {
      this.exceptionMessage = message;
    } else if (command === 'configurationDone') {
      this.configurationDoneMessage = message;
    }
  }

  /**
   * The DAP `runInTerminal` kind this launch asked for, when the client can
   * host one at all.
   *
   * Both hosted rows of the [DEBUG-FEATURES-LAUNCH-OUTPUT] routing table are
   * answered here. Recognising only `integratedTerminal` meant a launch that
   * asked for `externalTerminal` was forwarded to netcoredbg verbatim, no
   * `runInTerminal` was ever issued, and the debuggee quietly took the
   * adapter-hosted row instead of the one the configuration named.
   */
  public terminalKind(): 'integrated' | 'external' | undefined {
    const args: unknown = this.launchMessage?.arguments;
    if (!isRecord(args)) return undefined;
    const console = typeof args.console === 'string' ? args.console : '';
    const kind = TERMINAL_KINDS.get(console);
    if (kind === undefined) return undefined;
    const initArgs: unknown = this.initializeMessage?.arguments;
    return isRecord(initArgs) && initArgs.supportsRunInTerminalRequest === true ? kind : undefined;
  }

  /** The launch asked for a terminal VS Code can host. */
  public wantsTerminal(): boolean {
    return this.terminalKind() !== undefined;
  }

  /** Answer the launch and ask VS Code to host the debuggee in a terminal. */
  public startTerminalLaunch(): void {
    const launch = this.launchMessage;
    if (launch === undefined) return;
    this.host.fire({
      type: 'response',
      request_seq: this.host.seqOf(launch),
      command: 'launch',
      success: true,
      body: {},
    });
    const args = isRecord(launch.arguments) ? launch.arguments : {};
    const program = typeof args.program === 'string' ? args.program : '';
    const argv = Array.isArray(args.args) ? args.args.map(String) : [];
    const debuggee = ['dotnet', program, ...argv];
    // On POSIX, `exec` replaces the terminal shell with the debuggee, so the
    // shell pid the client reports IS the dotnet process to attach to.
    // Windows' terminal shells have no `exec`; the client's processId is used
    // when present and the launch falls back to adapter-hosted otherwise.
    const command = process.platform === 'win32' ? debuggee : ['exec', ...debuggee];
    const terminalArgs: Record<string, unknown> = {
      kind: this.terminalKind() ?? 'integrated',
      title: 'SharpLsp Debug',
      cwd: typeof args.cwd === 'string' ? args.cwd : undefined,
      args: command,
    };
    if (isRecord(args.env)) terminalArgs.env = args.env;
    const seq = this.nextSeq;
    this.nextSeq += 1;
    this.ourReverseSeqs.add(seq);
    this.host.fire({ seq, type: 'request', command: 'runInTerminal', arguments: terminalArgs });
  }

  /** VS Code hosted the debuggee; respawn the adapter attached to it. */
  public onTerminalResponse(message: DapMessage): void {
    const body = isRecord(message.body) ? message.body : {};
    // Windows' terminal shells cannot `exec` the debuggee, so the shell pid is
    // NOT the dotnet process; only an explicit processId may be attached to.
    const attachable =
      process.platform === 'win32' ? body.processId : (body.processId ?? body.shellProcessId);
    const pid = Number(attachable ?? 0);
    if (this.cancelledTerminalSeqs.delete(Number(message.request_seq))) {
      // This process was launched for OUR cancelled terminal request, not a
      // user's attach target. A late response must never restart the session.
      if (message.success === true && Number.isInteger(pid) && pid > 0) {
        const ended = signalPid(pid, 'SIGKILL');
        info(
          this.app,
          ended.ok
            ? 'Ended cancelled terminal debuggee.'
            : `Could not end cancelled terminal debuggee: ${ended.error}`,
        );
      }
      return;
    }
    if (message.success !== true || !Number.isInteger(pid) || pid <= 0) {
      // Degrade honestly rather than kill the session: respawn the adapter
      // plainly and run the launch through it, adapter-hosted. The debuggee
      // will not live in the terminal, but debugging still works.
      this.host.respawn([], () => {
        this.replayHandshake({ withLaunch: true });
      });
      return;
    }
    this.host.respawn(['--attach', String(pid)], () => {
      this.replayHandshake();
      this.terminalDebuggee = pid;
    });
  }

  /**
   * Observe one adapter message on its way to VS Code. The adapter now
   * ATTACHES to a program VS Code started, so it never names that program in a
   * `process` event, and the terminal's shell only becomes the program when it
   * execs it. The first module the runtime loads proves it has: announce the
   * program then, as an adapter-hosted launch would, so the workbench and the
   * profiler learn the debuggee's pid ([DEBUG-FEATURES-LAUNCH-OUTPUT],
   * [PROFILER-SHARED-LIBRARY-VSCODE]).
   */
  public observeChild(message: DapMessage): void {
    if (message.type === 'response') this.pendingConfiguration.delete(Number(message.request_seq));
    if (message.type === 'event' && message.event === 'process') this.processStarted = true;
    const pid = this.terminalDebuggee;
    if (pid === undefined || message.type !== 'event' || message.event !== 'module') return;
    this.terminalDebuggee = undefined;
    this.announceTerminalDebuggee(pid);
  }

  /** Name the terminal-hosted program in a `process` event. */
  private announceTerminalDebuggee(pid: number): void {
    const program = this.launchMessage?.arguments;
    const name =
      isRecord(program) && typeof program.program === 'string' ? program.program : String(pid);
    this.host.fire({
      type: 'event',
      event: 'process',
      body: { name, systemProcessId: pid, isLocalProcess: true, startMethod: 'launch' },
    });
  }

  /**
   * Whether a refused `configurationDone` is netcoredbg giving up on a launched
   * runtime that missed its five-second startup wait: a plain launch whose
   * debuggee never announced a process. A cold machine (the first `dotnet`
   * start on a runner) misses that window and the refusal ends the session
   * before any breakpoint binds. The answer stays owed to the client, so the
   * respawn's replayed `configurationDone` delivers it. Once only: a second
   * refusal is the truth. [DEBUG-FEATURES-LAUNCH]
   */
  public retriesColdStart(message: DapMessage): boolean {
    const plainLaunch = this.launchMessage?.command === 'launch' && !this.wantsTerminal();
    const refused = message.command === 'configurationDone' && message.success === false;
    if (!refused || !plainLaunch || this.processStarted || this.coldStartRetried) return false;
    this.coldStartRetried = true;
    this.pendingConfiguration.add(Number(message.request_seq));
    return true;
  }

  /** Kill and respawn the adapter for `restart`, then replay the handshake. */
  public restart(): void {
    this.host.respawn([], () => {
      this.replayHandshake();
    });
  }

  /** initialize + launch again; breakpoint replay waits for `initialized`. */
  private replayHandshake(options: { withLaunch?: boolean } = {}): void {
    const initialize = this.initializeMessage;
    const launch = this.launchMessage;
    if (initialize !== undefined) {
      this.swallow.add(this.host.seqOf(initialize));
      this.host.write(initialize);
    }
    if (launch !== undefined && (options.withLaunch === true || !this.wantsTerminal())) {
      this.swallow.add(this.host.seqOf(launch));
      this.host.write(launch);
    }
  }

  /** Replay the client's breakpoint/exception/configuration sequence. */
  public replayConfiguration(): void {
    const messages = [
      ...this.breakpointRequests.values(),
      this.functionBreakpointsMessage,
      this.exceptionMessage,
      this.configurationDoneMessage,
    ];
    for (const message of messages) {
      if (message === undefined) continue;
      const seq = this.host.seqOf(message);
      // A request held during replacement is still owed its first response.
      if (!this.pendingConfiguration.has(seq)) this.swallow.add(seq);
      this.host.write(message);
    }
  }

  /** The last `setBreakpoints` request a source's breakpoints were set by. */
  private breakpointRequestFor(path: string): DapMessage | undefined {
    return this.breakpointRequests.get(path);
  }

  /**
   * The last `setBreakpoints` arguments a source recorded, or a bare source.
   *
   * Run-to-cursor merges its temporary breakpoint into the source's CURRENT
   * set, so it needs the arguments the client last armed that source with —
   * which is exactly what the replayer already records.
   */
  public breakpointArgumentsFor(path: string): Record<string, unknown> {
    const recorded = this.breakpointRequestFor(path);
    return recorded !== undefined && isRecord(recorded.arguments)
      ? recorded.arguments
      : { source: { path } };
  }

  /** Consume one replayed response so it never reaches VS Code. */
  public swallowResponse(requestSeq: number): boolean {
    return this.swallow.delete(requestSeq);
  }

  /** Replay responses to swallow: the client's original requests were answered. */
  private readonly swallow = new Set<number>();

  /** Seqs the router issued itself for its reverse `runInTerminal` request. */
  private readonly ourReverseSeqs = new Set<number>();
  private readonly cancelledTerminalSeqs = new Set<number>();
  private nextSeq = 2_000_000;

  /** Cancel pending launches without forgetting ownership of their late replies. */
  public cancelTerminalLaunch(): boolean {
    for (const seq of this.ourReverseSeqs) this.cancelledTerminalSeqs.add(seq);
    return this.ourReverseSeqs.size > 0;
  }

  /** Was this reverse-request response answering OUR `runInTerminal`? */
  public isOurReverseResponse(requestSeq: number): boolean {
    return this.ourReverseSeqs.delete(requestSeq);
  }
}
