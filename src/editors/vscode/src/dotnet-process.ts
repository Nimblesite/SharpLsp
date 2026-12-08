/**
 * One place where the Test Explorer shells out to `dotnet` — or, for a .NET
 * Framework test module `dotnet` cannot host, to the module itself.
 *
 * Discovery (`test-discovery.ts`) and execution (`testing.ts`) previously each
 * carried their own `execFile` wrapper with different timeouts, different buffer
 * limits and different failure semantics — the run path capped stdout at Node's
 * 1 MiB default and gave up after 60 s, which a cold `dotnet test` on Windows
 * blows through during restore alone. Both now go through this module.
 *
 * The runner NEVER throws: it resolves a {@link DotnetRun} describing what the
 * process produced, and the caller decides whether that is usable. A killed
 * process is reported separately from a non-zero exit, because killed output is
 * TRUNCATED and must never be parsed as if it were complete.
 *
 * Implements [TEST-ENV-LOCALE] and [NETFX-TEST-MTP].
 */

import { spawn, type ChildProcess, type SpawnOptions } from 'node:child_process';
import { fileStemOf, portableFileNameOf } from './paths';
import type { CancellationToken } from 'vscode';
import { info } from './log.js';
import { err, ok, type Result } from './result.js';
import { dotnetPath } from './state.js';
import { getErrorMessage } from './utils.js';

/**
 * `dotnet test` restores, builds and then runs. On a cold Windows agent the
 * restore alone can take minutes, so the ceiling is generous; the caller's
 * cancellation, not this timeout, is the normal way a run ends early.
 */
export const DOTNET_TIMEOUT_MS = 600_000;

/**
 * Per-invocation ceiling for test execution (`dotnet test`, `dotnet vstest`,
 * MTP module runs), strictly below `REAL_REPO_MS` (600 s) so a hung child is
 * terminated and logged inside the run instead of burning the whole suite
 * budget silently ([DIST-CI-VSIX-SHARDS-TIMEOUTS], #705).
 */
export const TEST_RUN_TIMEOUT_MS = 240_000;

const MAX_LOGGED_FILTER_CHARS = 120;
const VSTEST_FILTER_PREFIX = '--TestCaseFilter:';

/** A full solution build log easily exceeds Node's 1 MiB default. */
export const DOTNET_MAX_BUFFER = 64 * 1024 * 1024;

/**
 * Every outcome this module reports is decided by matching ENGLISH text that the
 * .NET CLI and VSTest emit ("Passed!", "Error Message:", "Test run for "). Those
 * strings are localized, so on a non-English machine — a German or Japanese
 * Windows install is the common case — the parse silently fails and every test
 * reads as failed. Pinning the CLI's UI language makes the output we parse
 * deterministic regardless of the host's locale.
 */
export const DOTNET_CLI_LANGUAGE = 'en-US';

/** What one invocation produced. Never an exception. */
export interface DotnetRun {
  readonly stdout: string;
  readonly stderr: string;
  /** Spawn failure or non-zero exit. */
  readonly failed: boolean;
  /**
   * Killed by the timeout or a signal. `stdout` is truncated at an arbitrary
   * point, so a partial listing must not be mistaken for a complete one.
   */
  readonly killed: boolean;
  /**
   * The code the process exited with on its own terms; `undefined` when it
   * never started, or was killed before it could exit. Callers that give an
   * exit code a meaning read it here, never out of {@link errorMessage}: that
   * text names the program, and it is stderr whenever stderr said anything.
   */
  readonly exitCode: number | undefined;
  /** Diagnostic for logs when `failed` is true. */
  readonly errorMessage: string | undefined;
}

/**
 * Absolute path to the `dotnet` executable resolved at activation
 * ([DIST-RUNTIME-ACQUIRE]). `dotnet` is NOT necessarily on `$PATH` — an
 * off-PATH SDK install is exactly what the acquisition step exists to handle —
 * so discovery and test runs use the centralized SDK Signal ([VSCODE-REACTIVITY-STATE]).
 */
export function configureDotnet(executablePath: string | undefined): void {
  dotnetPath.value = executablePath === '' ? undefined : executablePath;
}

/** The executable currently in use, for logging and assertions. */
export function currentDotnetExecutable(): string {
  const configured = dotnetPath.peek();
  return configured === undefined || configured === '' ? 'dotnet' : configured;
}

/** The environment a `dotnet` child inherits, with the UI language pinned. */
function dotnetEnv(extra?: Readonly<Record<string, string>>): NodeJS.ProcessEnv {
  return { ...process.env, ...(extra ?? {}), DOTNET_CLI_UI_LANGUAGE: DOTNET_CLI_LANGUAGE };
}

/**
 * Optional per-invocation extensions to one {@link runDotnet} call.
 *
 * A test DEBUG run needs both: `VSTEST_HOST_DEBUG=1` in the child environment,
 * and sight of the output AS IT ARRIVES — the waiting test host announces its
 * pid and then blocks until a debugger attaches, so a caller that only sees
 * output at exit would wait on a process that is waiting on the caller.
 * Spec: [DEBUG-FEATURES-TESTS].
 */
export interface DotnetHooks {
  /** Extra environment merged over the inherited one (UI language stays pinned). */
  readonly env?: Readonly<Record<string, string>>;
  /** Observes every stdout/stderr chunk as it arrives. */
  readonly onOutput?: (chunk: string) => void;
  /** Observes the pid of the process just started, before any of its output. */
  readonly onStart?: (pid: number) => void;
}

/**
 * Run `dotnet` and resolve with everything it produced. Never rejects.
 *
 * `signal` is the caller's STOP: aborting it TERMINATES the invocation and
 * everything it spawned, instead of leaving the caller awaiting a process it no
 * longer wants. Without it, a Test Explorer run that batches the whole selection
 * into one `dotnet test` could not be stopped at all once the batch had started.
 *
 * Built on `spawn`, not `execFile`: `execFile` DROPS the `detached` option, and
 * without a process group of its own only the `dotnet` parent can be signalled —
 * leaving the testhost GRANDCHILD running the very tests the user just stopped.
 */
export async function runDotnet(
  args: readonly string[],
  cwd: string,
  timeoutMs: number = DOTNET_TIMEOUT_MS,
  signal?: AbortSignal,
  hooks?: DotnetHooks,
): Promise<DotnetRun> {
  return await runProcess(currentDotnetExecutable(), args, cwd, timeoutMs, signal, hooks);
}

/**
 * Run `program` exactly the way {@link runDotnet} runs `dotnet`: the same
 * pinned UI language, output ceiling, timeout, and whole-tree stop.
 *
 * A .NET Framework test module is an `.exe` that `dotnet` cannot host, so it
 * is started as ITSELF ([NETFX-TEST-MTP]) — and it must be stoppable, bounded
 * and reported like every `dotnet` child, or ⏹ would leave its tests running.
 * Never rejects.
 */
export async function runProcess(
  program: string,
  args: readonly string[],
  cwd: string,
  timeoutMs: number = DOTNET_TIMEOUT_MS,
  signal?: AbortSignal,
  hooks?: DotnetHooks,
): Promise<DotnetRun> {
  const capture = freshCapture(program, args);
  if (signal?.aborted === true) return terminated(capture, CANCELLED);
  const child = startChild(program, args, spawnOptions(cwd, hooks?.env));
  if (!child.ok) return failedToRun(capture, child.error);
  if (child.value.pid !== undefined) hooks?.onStart?.(child.value.pid);
  return await supervise(child.value, capture, { timeoutMs, signal, onOutput: hooks?.onOutput });
}

/**
 * Spawn `program`, turning a SYNCHRONOUS throw into an error.
 *
 * `spawn` throws most violently when the argument vector exceeds the Windows
 * command-line ceiling: `spawn ENAMETOOLONG`, before any 'error' event could
 * fire. {@link runProcess} never rejects, so the throw becomes a failed run the
 * caller can report, instead of blowing the run handler out of VS Code's
 * Testing view with "An error occurred attempting to run tests".
 */
function startChild(
  program: string,
  args: readonly string[],
  options: SpawnOptions,
): Result<ChildProcess> {
  try {
    return ok(spawn(program, [...args], options));
  } catch (spawnError: unknown) {
    return err(
      spawnError instanceof Error
        ? spawnError.message
        : `${programName(program)} failed to start: ${String(spawnError)}`,
    );
  }
}

/** What a running child is watched for, besides its own exit. */
interface Watch {
  readonly timeoutMs: number;
  readonly signal: AbortSignal | undefined;
  readonly onOutput: ((chunk: string) => void) | undefined;
}

/** Collect a started child's output until it exits, fails, or is stopped. */
async function supervise(child: ChildProcess, capture: Capture, watch: Watch): Promise<DotnetRun> {
  return await new Promise<DotnetRun>((resolve) => {
    absorbOutput(capture, child, watch.onOutput);
    const timer = setTimeout(() => {
      kill(capture, child, `timed out after ${String(watch.timeoutMs)}ms`);
    }, watch.timeoutMs);
    const detach = watchAbort(capture, child, watch.signal);
    const settle = (run: DotnetRun): void => {
      clearTimeout(timer);
      detach();
      resolve(run);
    };
    child.once('error', (error: Error) => {
      settle(failedToRun(capture, error.message));
    });
    child.once('close', (code, signalName) => {
      settle(toRun(capture, code, signalName));
    });
  });
}

/** A live `AbortSignal`, and the subscription keeping it fed. */
export interface Cancellation {
  readonly signal: AbortSignal;
  /** Unsubscribe from the token. Always call it once the run has settled. */
  readonly dispose: () => void;
}

/**
 * Bridge VS Code's ⏹ onto the {@link AbortSignal} {@link runDotnet} takes.
 *
 * It lives here rather than at each call site so every `dotnet` invocation the
 * extension makes can be made stoppable the same way.
 */
export function cancellationSignal(token: CancellationToken): Cancellation {
  const controller = new AbortController();
  if (token.isCancellationRequested) controller.abort();
  const subscription = token.onCancellationRequested(() => {
    controller.abort();
  });
  return {
    signal: controller.signal,
    dispose: () => {
      subscription.dispose();
    },
  };
}

/** Why a child was terminated, when the reason was cancellation. */
const CANCELLED = 'cancelled';

/** Output accumulated so far, plus why (if at all) the child was terminated. */
interface Capture {
  /** The program's name in every message: `dotnet`, or a test module's name. */
  readonly program: string;
  /** Bounded single-line command summary for timeout/cancellation logs (#705). */
  readonly command: string;
  stdout: string;
  stderr: string;
  /** Set once this module kills the child: timeout, overflow or cancellation. */
  reason: string | undefined;
}

/** An empty capture for one invocation of `program`. */
function freshCapture(program: string, args: readonly string[]): Capture {
  return {
    program: programName(program),
    command: formatCommand(program, args),
    stdout: '',
    stderr: '',
    reason: undefined,
  };
}

/** Bounded single-line command summary for logs; collapses huge test filters (#705). */
export function formatCommand(program: string, args: readonly string[]): string {
  return [programName(program), ...args.map((arg, index) => redactArg(arg, args[index - 1]))].join(
    ' ',
  );
}

/** Shorten long filter values while keeping subcommand, target, and TFM flags intact. */
function redactArg(arg: string, previous: string | undefined): string {
  if (previous === '--filter' && arg.length > MAX_LOGGED_FILTER_CHARS) {
    return `<${String(arg.length)} chars>`;
  }
  if (arg.startsWith(VSTEST_FILTER_PREFIX)) {
    const value = arg.slice(VSTEST_FILTER_PREFIX.length);
    if (value.length > MAX_LOGGED_FILTER_CHARS) {
      return `${VSTEST_FILTER_PREFIX}<${String(value.length)} chars>`;
    }
  }
  return arg;
}

/**
 * `dotnet` for any spelling of the `dotnet` executable — bare, or the absolute
 * `…\dotnet.exe` activation resolved — and a module's own name otherwise.
 */
function programName(program: string): string {
  return fileStemOf(portableFileNameOf(program));
}

/** The two streams a capture holds, and nothing else of it. */
function outputOf(capture: Capture): Pick<DotnetRun, 'stdout' | 'stderr'> {
  return { stdout: capture.stdout, stderr: capture.stderr };
}

/** A child that never ran: it could not be spawned, or failed to start. */
function failedToRun(capture: Capture, message: string): DotnetRun {
  return {
    ...outputOf(capture),
    failed: true,
    killed: false,
    exitCode: undefined,
    errorMessage: message,
  };
}

/**
 * Spawn options for one invocation.
 *
 * On POSIX the child is `detached` so it LEADS ITS OWN PROCESS GROUP, which is
 * what makes {@link terminateTree} able to reap the testhost grandchild too.
 * Windows has no such groups, so `taskkill /T` walks the tree there instead.
 */
function spawnOptions(cwd: string, extraEnv?: Readonly<Record<string, string>>): SpawnOptions {
  return {
    cwd,
    env: dotnetEnv(extraEnv),
    stdio: ['ignore', 'pipe', 'pipe'],
    detached: process.platform !== 'win32',
    windowsHide: true,
  };
}

/** Stream both pipes into `capture`, enforcing the output ceiling as they grow. */
function absorbOutput(
  capture: Capture,
  child: ChildProcess,
  onOutput?: (chunk: string) => void,
): void {
  child.stdout?.setEncoding('utf8');
  child.stderr?.setEncoding('utf8');
  child.stdout?.on('data', (chunk: string) => {
    capture.stdout += chunk;
    onOutput?.(chunk);
    enforceCeiling(capture, child);
  });
  child.stderr?.on('data', (chunk: string) => {
    capture.stderr += chunk;
    onOutput?.(chunk);
    enforceCeiling(capture, child);
  });
}

/** A run whose output outgrew the ceiling is killed; its output is truncated. */
function enforceCeiling(capture: Capture, child: ChildProcess): void {
  if (capture.stdout.length + capture.stderr.length <= DOTNET_MAX_BUFFER) return;
  kill(capture, child, `output exceeded ${String(DOTNET_MAX_BUFFER)} bytes`);
}

/** Terminate `child` when `signal` aborts; the returned function unsubscribes. */
function watchAbort(
  capture: Capture,
  child: ChildProcess,
  signal: AbortSignal | undefined,
): () => void {
  if (signal === undefined) return () => undefined;
  const onAbort = (): void => {
    kill(capture, child, CANCELLED);
  };
  signal.addEventListener('abort', onAbort, { once: true });
  return () => {
    signal.removeEventListener('abort', onAbort);
  };
}

/** Terminate the tree once, recording why so the caller can be told. */
function kill(capture: Capture, child: ChildProcess, reason: string): void {
  if (capture.reason !== undefined) return;
  capture.reason = reason;
  info(
    `Terminating ${capture.program} (pid ${String(child.pid ?? -1)}): ${reason}; cmd=${capture.command}`,
  );
  terminateTree(child);
}

/** How long a tree gets to exit on SIGTERM before it is SIGKILLed. */
const TREE_KILL_GRACE_MS = 3_000;

/** Kill the child AND everything it spawned — the tests live in a grandchild. */
function terminateTree(child: ChildProcess): void {
  const pid = child.pid;
  // A REAL pid or nothing. `process.kill(-0, …)` signals the CALLER'S OWN
  // process group, which in the extension host is every VS Code process there
  // is; a spawn that failed reports `undefined`, and `-undefined` is `NaN`.
  if (pid === undefined || !Number.isInteger(pid) || pid <= 0) {
    info(`Refusing to terminate a dotnet invocation with no real pid (${String(pid)})`);
    return;
  }
  if (process.platform === 'win32') {
    terminateWindowsTree(pid);
    return;
  }
  report(killGroup(pid, 'SIGTERM'), pid);
  setTimeout(() => {
    if (child.exitCode === null && child.signalCode === null)
      report(killGroup(pid, 'SIGKILL'), pid);
  }, TREE_KILL_GRACE_MS).unref();
}

/** Signal a whole process GROUP, reporting rather than throwing on failure. */
function killGroup(pid: number, signal: NodeJS.Signals): Result<void> {
  try {
    process.kill(-pid, signal);
    return ok(undefined);
  } catch (error: unknown) {
    return err(getErrorMessage(error));
  }
}

/** Log a failed kill; an already-reaped tree is the ordinary reason. */
function report(outcome: Result<void>, pid: number): void {
  if (!outcome.ok) info(`Could not signal dotnet process group ${String(pid)}: ${outcome.error}`);
}

/**
 * `taskkill /t /f` over the whole tree, REPORTING what it actually did.
 *
 * The POSIX branch reports every signal it fails to deliver. This one used to
 * spawn `taskkill`, `unref` it, and discard both its exit code and its stderr —
 * so a kill that never happened (access denied, a pid already gone, a tree
 * re-parented out from under it) was indistinguishable in the log from one that
 * worked. A testhost that survived then went on writing results for a run the
 * user had already stopped, with nothing recorded to say why.
 */
function terminateWindowsTree(pid: number): void {
  const child = spawn('taskkill', ['/pid', String(pid), '/t', '/f'], { windowsHide: true });
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', (chunk: string) => {
    stderr += chunk;
  });
  child.on('error', (error: Error) => {
    info(`taskkill could not run for pid ${String(pid)}: ${error.message}`);
  });
  child.on('exit', (code: number | null) => {
    if (code === 0) return;
    info(
      `taskkill left tree ${String(pid)} alive (exit ${String(code)}): ${stderr.trim() || 'no detail'}`,
    );
  });
  child.unref();
}

/** Shape a finished child into a {@link DotnetRun}. */
function toRun(
  capture: Capture,
  code: number | null,
  signalName: NodeJS.Signals | null,
): DotnetRun {
  if (capture.reason !== undefined) return terminated(capture, capture.reason);
  if (signalName !== null) return terminated(capture, `killed by ${signalName}`);
  const exitCode = code ?? undefined;
  if (exitCode === 0) {
    return {
      ...outputOf(capture),
      failed: false,
      killed: false,
      exitCode,
      errorMessage: undefined,
    };
  }
  const trimmed = capture.stderr.trim();
  const exited = `${capture.program} exited with code ${String(exitCode ?? -1)}`;
  return {
    ...outputOf(capture),
    failed: true,
    killed: false,
    exitCode,
    errorMessage: trimmed === '' ? exited : trimmed,
  };
}

/**
 * A run the child did NOT complete on its own terms.
 *
 * `killed` is reported separately from a non-zero exit because killed output is
 * TRUNCATED at an arbitrary point and must never be parsed as a complete
 * listing — see {@link DotnetRun}.
 */
function terminated(capture: Capture, reason: string): DotnetRun {
  return {
    ...outputOf(capture),
    failed: true,
    killed: true,
    exitCode: undefined,
    errorMessage: `${capture.program} was terminated: ${reason}`,
  };
}
