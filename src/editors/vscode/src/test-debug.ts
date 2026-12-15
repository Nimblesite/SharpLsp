// Debugging a unit test through the Test Explorer's Debug profile.
//
// Implements [DEBUG-FEATURES-TESTS]: the selection runs in ONE `dotnet test`
// with `VSTEST_HOST_DEBUG=1`, each test host prints `Process Id: <pid>, Name:
// <name>` and waits, and SharpLsp attaches the `sharplsp-coreclr` debugger to
// that waiting TEST HOST child — never to the parent `dotnet test`, which only
// spawns the host and loads no user code. The attach configuration carries
// `justMyCode: true` ("Just My Code in test context | launch config | P1") and
// the [DEBUG-FEATURES-TESTS] marker dap-attach.ts uses to resume the host's
// own `Debugger.Break()` so the first visible stop is the user's breakpoint.
//
// The run's output is mirrored into a live `SharpLsp Test Debug` terminal —
// the run itself must be spawned by the extension so this module can read the
// host announcements, so the terminal is a pseudoterminal fed the same stream.
// A debug run never writes the result cache: its outcomes are distorted by the
// debugging itself (a session stopped mid-test reports nothing), so the last
// REAL run's result stands.
//
// Nothing here throws: attach refusals surface through the attach resolver's
// one-message contract and ABORT the run — a test host left waiting for a
// debugger that never comes would wedge the controller's queue forever.
import * as vscode from 'vscode';
import { DEBUG_TYPE } from './constants';
import { whenDebugSessionArmed } from './debug';
import { TEST_HOST_ATTACH_FLAG, TEST_HOST_RELEASE_FLAG } from './dap-attach';
import { announcesEnd } from './dap-debuggee';
import { asksToStop } from './dap-shutdown';
import { error, info, warn } from './log';
import type { TestRunOptions, TestRunOutcome } from './test-execution';
import { TestHostWatcher } from './test-host-announce';
import { filterBatches } from './test-filter';
import { runTarget } from './test-targets';
import { isRecord } from './utils';
import type { App } from './app.js';

/**
 * The child environment of a test DEBUG run.
 *
 * `VSTEST_HOST_DEBUG=1` makes every test host announce its pid and wait for a
 * debugger. `VSTEST_RUNNER_DEBUG=0` pins the PARENT runner to NOT wait even if
 * the user's environment set it: the runner announces the same-shaped line,
 * and attaching to it is exactly the wrong-process defect this module exists
 * to prevent. Spec: [DEBUG-FEATURES-TESTS].
 */
export const TEST_HOST_DEBUG_ENV: Readonly<Record<string, string>> = {
  VSTEST_HOST_DEBUG: '1',
  VSTEST_RUNNER_DEBUG: '0',
  // A Microsoft.Testing.Platform module IS the test host — there is no
  // `testhost.dll` child — and it waits on its OWN variable. Both are set
  // because each runner ignores the other's, so one environment serves both
  // and no runner flag has to be threaded through this flow.
  // Spec: [TEST-MTP-DEBUG].
  TESTINGPLATFORM_WAIT_ATTACH_DEBUGGER: '1',
};

/** The terminal the Debug profile mirrors the run's output into. */
export const TEST_DEBUG_TERMINAL_NAME = 'SharpLsp Test Debug';

export { announcedTestHostPid, TestHostWatcher } from './test-host-announce';

/**
 * How long a debug run may live. A debuggee parked on a breakpoint is the
 * POINT of the exercise, so the ordinary `dotnet` ceiling (10 minutes) would
 * kill the run under the user mid-thought; ⏹ and stopping the debug session
 * are the intended exits, and this ceiling only reaps a run nobody ended.
 */
const DEBUG_RUN_CEILING_MS = 24 * 60 * 60 * 1_000;

/** What the debug flow needs from the owning test controller. */
export interface TestDebugHost {
  /** Serialise behind every other `dotnet` invocation the controller makes. */
  enqueue<T>(work: () => Promise<T>): Promise<T>;
  /**
   * Start the selection with whichever runner the last discovery sweep chose.
   * The debug flow is identical for both; only the command differs.
   * Spec: [TEST-MTP-DEBUG].
   */
  runSelection(
    ids: readonly string[],
    cwd: string,
    options: TestRunOptions,
  ): Promise<TestRunOutcome>;
  /** Report a finished invocation onto the RUN — never onto the result cache. */
  finish(run: vscode.TestRun, tests: readonly vscode.TestItem[], outcome: TestRunOutcome): void;
}

/** The attach configuration aimed at one waiting test host. */
export function testHostAttachConfig(pid: number, label: string): vscode.DebugConfiguration {
  return {
    type: DEBUG_TYPE,
    request: 'attach',
    name: label,
    processId: pid,
    justMyCode: true,
    [TEST_HOST_ATTACH_FLAG]: true,
  };
}

/**
 * A read-only pseudoterminal mirroring the debug run's output.
 *
 * VS Code only delivers pseudoterminal writes after `open`, so early output is
 * buffered. The USER closing the terminal cancels the run; the run ending
 * closes the terminal.
 */
class DebugRunTerminal implements vscode.Pseudoterminal {
  private readonly writeEmitter = new vscode.EventEmitter<string>();
  private readonly closeEmitter = new vscode.EventEmitter<void>();
  public readonly onDidWrite = this.writeEmitter.event;
  public readonly onDidClose = this.closeEmitter.event;
  private buffered = '';
  private opened = false;
  private ended = false;

  constructor(
    private readonly app: App,
    private readonly onUserClose: () => void,
  ) {}

  public open(): void {
    this.opened = true;
    if (this.buffered.length > 0) {
      this.writeEmitter.fire(this.buffered);
      this.buffered = '';
    }
    // A run that ended before VS Code opened the terminal fired its close into
    // the void: VS Code only listens once it has opened the pty. Close now, or
    // the terminal outlives its run as a ghost beside the next one.
    if (this.ended) this.closeEmitter.fire();
  }

  /** VS Code's notice that the USER disposed the terminal. */
  public close(): void {
    if (this.ended) return;
    // Closing the terminal is a STOP gesture: it aborts the `dotnet test` tree
    // and with it the host being debugged. Said out loud, because the symptom
    // otherwise is a debug session that dies seconds after it attached with
    // nothing anywhere explaining why.
    info(this.app, 'Test debug: the run terminal was closed; aborting the run');
    this.onUserClose();
  }

  /** Mirror one output chunk, normalised to the CRLF terminals require. */
  public write(chunk: string): void {
    const text = chunk.replaceAll('\r\n', '\n').replaceAll('\n', '\r\n');
    if (!this.opened) {
      this.buffered += text;
      return;
    }
    this.writeEmitter.fire(text);
  }

  /** The run is over; close the terminal window. */
  public end(): void {
    if (this.ended) return;
    this.ended = true;
    if (this.opened) this.closeEmitter.fire();
  }
}

/**
 * Debug `tests`: one `dotnet test` under VSTEST_HOST_DEBUG, attached to each
 * waiting host. Resolves once the first attach attempt settles OR the run
 * ends without ever producing a waiting host (a build failure), whichever
 * comes first — the run itself continues until the debugged tests finish, and
 * its outcomes land on `run` when they do.
 */
export async function debugSelectedTests(
  app: App,
  host: TestDebugHost,
  run: vscode.TestRun,
  tests: readonly vscode.TestItem[],
  token: vscode.CancellationToken,
  cwd: string,
  filterIds: readonly string[] = tests.map((test) => test.id),
): Promise<void> {
  await new DebugRunFlow(app, host, run, tests, cwd, filterIds).start(token);
}

/** One Debug-profile gesture: the run, its terminal, and its attaches. */
class DebugRunFlow {
  /** Aborting kills the whole `dotnet test` tree — no host is left waiting. */
  private readonly stop = new AbortController();
  private readonly ownedPids = new Set<number>();
  /** Every process this run STARTED; a test host announced by none of them is a child. */
  private readonly startedPids = new Set<number>();
  /** The live session on each pid this flow attached to. */
  private readonly sessions = new Map<number, vscode.DebugSession>();
  /** Controllers detached on purpose: their `disconnect` is no Stop. */
  private readonly releasedPids = new Set<number>();
  /** Pids whose session terminate event has already fired. */
  private readonly endedPids = new Set<number>();
  /** Resolves `whenSessionEnded` promises as their sessions terminate. */
  private readonly endedWaiters = new Map<number, () => void>();
  private readonly sessionEnds = vscode.debug.onDidTerminateDebugSession((session) => {
    const pid = Number(session.configuration.processId);
    this.sessions.delete(pid);
    this.endedPids.add(pid);
    this.endedWaiters.get(pid)?.();
    this.endedWaiters.delete(pid);
  });
  private readonly stopObserver = vscode.debug.registerDebugAdapterTrackerFactory(DEBUG_TYPE, {
    createDebugAdapterTracker: (session) => this.trackStop(session),
  });
  private readonly terminal: DebugRunTerminal;
  private onFirstAttach: () => void = () => undefined;
  private readonly attached = new Promise<void>((resolve) => {
    this.onFirstAttach = resolve;
  });
  private announcements: Promise<void> = Promise.resolve();
  /** The run's terminal window, when the gesture opened one. */
  private window: vscode.Terminal | undefined;
  private finished = false;
  private readonly watcher = new TestHostWatcher((pid) => {
    this.queueHost(pid);
  });

  /** Queue one announcement; an unexpected error logs and ends the run. */
  private queueHost(pid: number): void {
    this.announcements = this.announcements
      .then(async (): Promise<void> => {
        await this.handleHost(pid);
      })
      .catch((cause: unknown): void => {
        error(this.app, `Test debug: handling a waiting host failed: ${String(cause)}`);
        this.stop.abort();
      });
  }

  constructor(
    private readonly app: App,
    private readonly host: TestDebugHost,
    private readonly run: vscode.TestRun,
    private readonly tests: readonly vscode.TestItem[],
    private readonly cwd: string,
    private readonly filterIds: readonly string[],
  ) {
    this.terminal = new DebugRunTerminal(app, () => {
      this.stop.abort();
    });
  }

  /** Race "a session exists" against "the run died before any host waited". */
  public async start(token: vscode.CancellationToken): Promise<void> {
    if (token.isCancellationRequested) this.stop.abort();
    const bridge = token.onCancellationRequested(() => {
      this.stop.abort();
    });
    // An already-cancelled gesture runs nothing worth showing: opening a
    // terminal for it only leaves a ghost beside the next run.
    if (!this.stop.signal.aborted) {
      this.window = vscode.window.createTerminal({
        name: TEST_DEBUG_TERMINAL_NAME,
        pty: this.terminal,
      });
      this.window.show(true);
    }
    try {
      await Promise.race([this.attached, this.settle()]);
    } finally {
      bridge.dispose();
    }
  }

  /** Run the invocation to completion and report it, whatever start() raced. */
  private async settle(): Promise<void> {
    try {
      const outcome = await this.invoke();
      const failure = outcome.failure === undefined ? '' : '; failure reported';
      info(
        this.app,
        `Test debug: the run ended with ${String(outcome.results.size)} result(s)${failure}`,
      );
      this.host.finish(this.run, this.tests, outcome);
    } catch (cause) {
      error(this.app, `Test debug run failed to settle: ${String(cause)}`);
    } finally {
      this.finished = true;
      this.stopObserver.dispose();
      this.sessionEnds.dispose();
      for (const release of this.endedWaiters.values()) release();
      this.endedWaiters.clear();
      this.run.end();
      this.terminal.end();
      // The pty's close only reaches a terminal VS Code has opened; disposing
      // the window itself closes one it never opened, too.
      this.window?.dispose();
    }
  }

  /** One queued, cancellable `dotnet test` with the host-debug environment. */
  private async invoke(): Promise<TestRunOutcome> {
    // A debug run is ALWAYS one invocation: every VSTest host under
    // `VSTEST_HOST_DEBUG=1` WAITS for a debugger attach, so chunking a huge
    // selection into batches would strand the second host's tests. A selection
    // too big for one command line runs UNFILTERED instead — every test in the
    // project runs, breakpoints in the selection still hit, and the run never
    // dies with `spawn ENAMETOOLONG` before a host can wait.
    const oversized = filterBatches(this.filterIds).length > 1;
    if (oversized) {
      warn(
        this.app,
        `Test debug: selection exceeds one command line; running unfiltered instead of ${String(
          this.filterIds.length,
        )} filtered tests`,
      );
    }
    const ids = oversized ? [] : this.filterIds;
    const target = runTarget(this.app);
    const options: TestRunOptions = {
      signal: this.stop.signal,
      timeoutMs: DEBUG_RUN_CEILING_MS,
      debug: true,
      hooks: {
        env: TEST_HOST_DEBUG_ENV,
        onOutput: (chunk) => {
          this.watcher.absorb(chunk);
          this.terminal.write(chunk);
        },
        onStart: (pid) => {
          this.startedPids.add(pid);
        },
      },
      ...(target === undefined ? {} : { target }),
    };
    return await this.releasingQueueOnAttach(ids, options);
  }

  /**
   * Run `dotnet test`, holding the shared `dotnet` queue only for the BUILD.
   *
   * The queue exists so a discovery sweep and a run cannot rebuild the same
   * `bin/`/`obj/` at once. A debug run is different in kind: under
   * VSTEST_HOST_DEBUG its `dotnet test` does not exit until the user has
   * finished debugging, so holding the queue for the whole invocation froze
   * the Test Explorer for as long as a breakpoint was held -- no discovery, no
   * other run, for minutes or hours. MEASURED: a sweep requested while a
   * debuggee was paused waited 39s and completed 2.7s after the session ended.
   *
   * The queue is released the moment a host is waiting and its attach has
   * settled, which is strictly after the build the queue is there to protect.
   * A run that dies before any host waits releases it just the same.
   */
  private async releasingQueueOnAttach(
    ids: readonly string[],
    options: TestRunOptions,
  ): Promise<TestRunOutcome> {
    const { started } = await this.host.enqueue(async () => {
      const running = this.host.runSelection(ids, this.cwd, options);
      await Promise.race([this.attached, running]);
      return { started: running };
    });
    return await started;
  }

  /**
   * Attach the SharpLsp debugger to one waiting test host. A refusal is
   * already reported by the attach resolver's one-message contract
   * ([DEBUG-FEATURES-LAUNCH-SCRIPT] rule 6 as the attach path inherits it),
   * and ABORTS the run: an unattached host waits forever.
   */
  private async attach(pid: number): Promise<void> {
    this.ownedPids.add(pid);
    info(this.app, `Test debug: attaching to waiting test host pid ${String(pid)}`);
    try {
      const config = testHostAttachConfig(pid, this.label());
      // Latched BEFORE the session can start: `onDidStartDebugSession` fires
      // while `startDebugging` is still resolving, so a listener registered
      // afterwards would miss its own session.
      const session = this.captureSession(pid);
      const started = await vscode.debug.startDebugging(this.folder(), config);
      if (!started) {
        warn(this.app, `Test debug: the workbench refused the attach to pid ${String(pid)}`);
        this.stop.abort();
      } else {
        await this.settleSession(await session, pid);
      }
    } catch (cause) {
      warn(this.app, `Test debug: attach to pid ${String(pid)} threw: ${String(cause)}`);
      this.stop.abort();
    } finally {
      this.onFirstAttach();
    }
  }

  /** A test host this run did NOT start announced `pid`: every process it DID
   * start still attached is that host's controller (MTP's TRX extension runs
   * one). DETACH from it — the test host's session is the one left. */
  private async releaseControllers(pid: number): Promise<void> {
    if (this.startedPids.has(pid)) return;
    for (const [owner, session] of this.sessions) {
      if (!this.startedPids.has(owner)) continue;
      this.releasedPids.add(owner);
      this.sessions.delete(owner);
      info(
        this.app,
        `Test debug: releasing controller pid ${String(owner)} for test host pid ${String(pid)}`,
      );
      await this.detachController(owner, session);
    }
  }

  /** Release one controller for real — its session TERMINATED, never a mere request reply — before any host is attached ([TEST-MTP-DEBUG]). */
  private async detachController(owner: number, session: vscode.DebugSession): Promise<void> {
    // Registered BEFORE the disconnect: the terminate event can beat the request.
    const ended = this.whenSessionEnded(owner);
    try {
      await session.customRequest('disconnect', { [TEST_HOST_RELEASE_FLAG]: true });
    } catch (cause) {
      warn(
        this.app,
        `Test debug: releasing controller pid ${String(owner)} failed: ${String(cause)}`,
      );
      this.stop.abort();
      return;
    }
    await ended;
  }

  /** Finished or dying: no release or attach may begin. */
  private done(): boolean {
    return this.finished || this.stop.signal.aborted;
  }

  /** Release the host's controllers, then attach it — its session ends last. */
  private async handleHost(pid: number): Promise<void> {
    if (this.done()) return;
    await this.releaseControllers(pid);
    if (this.done()) return;
    await this.attach(pid);
  }

  /** Settles once the session on `pid` TERMINATED — not a mere request reply — or at once when it already ended or the run is dying. */
  private async whenSessionEnded(pid: number): Promise<void> {
    if (this.endedPids.has(pid) || this.stop.signal.aborted) return;
    await new Promise<void>((resolve) => {
      const onAbort = (): void => {
        resolve();
      };
      this.stop.signal.addEventListener('abort', onAbort, { once: true });
      this.endedWaiters.set(pid, () => {
        this.stop.signal.removeEventListener('abort', onAbort);
        resolve();
      });
    });
  }

  /** Stop owns every host of this invocation; natural completion may advance frameworks. */
  private trackStop(session: vscode.DebugSession): vscode.DebugAdapterTracker | undefined {
    const pid = Number(session.configuration.processId);
    if (!this.ownedPids.has(pid)) return undefined;
    let ended = false;
    return {
      onDidSendMessage: (message: unknown) => {
        if (isRecord(message) && announcesEnd(message)) ended = true;
      },
      onWillReceiveMessage: (message: unknown) => {
        if (!isRecord(message) || ended || this.releasedPids.has(pid)) return;
        if (!asksToStop(message)) return;
        if (isRecord(message.arguments) && message.arguments.restart === true) return;
        this.stop.abort();
      },
    };
  }

  /**
   * The session the next `startDebugging` produces, matched by the pid this
   * flow aimed it at.
   *
   * Never rejects and never leaks the listener: the caller always awaits it,
   * and {@link settleSession} tolerates `undefined` for the case where the
   * workbench started something this flow cannot identify.
   */
  private async captureSession(pid: number): Promise<vscode.DebugSession | undefined> {
    return await new Promise((resolve) => {
      const listener = vscode.debug.onDidStartDebugSession((candidate) => {
        // Matched on the pid, not the session NAME: two hosts of one solution
        // are attached under labels that differ only by the tests selected, and
        // the workbench is free to decorate a name it displays. The pid is the
        // identity this flow actually chose.
        if (Number(candidate.configuration.processId) !== pid) return;
        listener.dispose();
        // Kept the moment it starts: a controller's test host can announce
        // itself before `startDebugging` has even resolved.
        this.sessions.set(pid, candidate);
        resolve(candidate);
      });
      // The workbench refusing the attach resolves `startDebugging` without
      // ever starting a session; the caller's `await` must not hang on that.
      this.stop.signal.addEventListener('abort', () => {
        listener.dispose();
        resolve(undefined);
      });
    });
  }

  /**
   * Wait for the session to be ARMED, not merely to have been created.
   *
   * `startDebugging` resolves once the session exists — before the breakpoints
   * it is about to send have been acknowledged, before `configurationDone`, and
   * long before the waiting host has loaded the test assembly those breakpoints
   * bind into. Reporting the attach as settled there is what makes the Debug
   * press look like it did nothing: the run hands control back while the
   * debugger is still coming up, so the user's breakpoint is not armed when the
   * host resumes (issue #233). Spec: [DEBUG-FEATURES-TESTS].
   */
  private async settleSession(
    session: vscode.DebugSession | undefined,
    pid: number,
  ): Promise<void> {
    if (session === undefined) return;
    await whenDebugSessionArmed(this.app, session);
    info(this.app, `Test debug: session for pid ${String(pid)} is armed and running`);
  }

  /** The workspace folder the debug session is scoped to. */
  private folder(): vscode.WorkspaceFolder | undefined {
    return (
      vscode.workspace.getWorkspaceFolder(vscode.Uri.file(this.cwd)) ??
      vscode.workspace.workspaceFolders?.[0]
    );
  }

  /** A session name the user can identify in the debug toolbar. */
  private label(): string {
    const first = this.tests[0]?.label ?? 'tests';
    return this.tests.length === 1
      ? `Debug test: ${first}`
      : `Debug ${String(this.tests.length)} tests`;
  }
}
