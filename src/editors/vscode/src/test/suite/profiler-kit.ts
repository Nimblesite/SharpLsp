// Tests for [PROFILER-SHARED-LIBRARY-VSCODE]. Shared seams of the profiler
// suites: the library's store through the extension API, the .NET fixture
// targets, and the wire commands the extension drives.
import * as assert from 'node:assert/strict';
import { spawn, type ChildProcess } from 'node:child_process';
import * as vscode from 'vscode';
import type { LanguageClient } from 'vscode-languageclient/node';
import {
  memoryDashboardState,
  memoryStatusText,
  profilerStatusText,
  type ProcessesProvider,
  type ProfilerStore,
} from '@nimblesite/lsp-profiler-ui';
import { activeMemorySession } from '@nimblesite/lsp-profiler-ui/out/src/memory-profiler';
import type {
  MemoryStartResult,
  MemoryStep,
  ProfileSessionList,
  RefGraph,
} from '@nimblesite/lsp-profiler-ui/out/src/wire-generated';
import type { SuspectedLeak as DashboardLeak } from '@nimblesite/lsp-profiler-ui/out/src/memory-dashboard';
import {
  closeAllEditors,
  EXTENSION_ID,
  pollUntilResult,
  setupLspTestSuite,
  teardownLspTestSuite,
} from './test-helpers';
import { ACTIVATION_MS, POLL_INTERVAL_MS, PROCESS_START_MS } from './test-timeouts';
import { buildFixture } from './profiler-fixtures';

export { buildFixture, fixtureFile, fixtureSource } from './profiler-fixtures';

/** The profiler's commands as the server advertises them. */
export function lspCommand(name: string): string {
  return `sharplsp.lspProfiler.${name}`;
}

/** The library's client-side commands under SharpLsp's prefix. */
export function uiCommand(name: string): string {
  return `sharplsp.profiler.${name}`;
}

interface ProfilerApi {
  profiler?: { ui: { store: ProfilerStore; processes: ProcessesProvider } };
  getLspClient?: () => LanguageClient | undefined;
}

/** The live profiler store published by the extension. */
export function profilerStore(): ProfilerStore {
  const api = vscode.extensions.getExtension<ProfilerApi>(EXTENSION_ID)?.exports;
  const store = api?.profiler?.ui.store;
  assert.ok(store, 'the extension must publish the profiler store');
  return store;
}

/** The processes tree's data provider: the rows the panel renders. */
export function processesProvider(): ProcessesProvider {
  const provider =
    vscode.extensions.getExtension<ProfilerApi>(EXTENSION_ID)?.exports?.profiler?.ui.processes;
  assert.ok(provider, 'the extension must publish the processes provider');
  return provider;
}

/** The top-level rows of the processes panel as it renders them now. */
export function panelRows(): vscode.TreeItem[] {
  return processesProvider().getChildren();
}

/** The panel row of `pid`, searching inside group headers too. */
export function rowOf(pid: number): vscode.TreeItem | undefined {
  const provider = processesProvider();
  const rows = provider
    .getChildren()
    .flatMap((item) =>
      item.contextValue === 'processGroup' ? provider.getChildren(item) : [item],
    );
  return rows.find((item) => item.id === `process:${pid}`);
}

/** A row's tooltip as plain text. */
export function tooltipText(item: vscode.TreeItem): string {
  const tip = item.tooltip;
  return typeof tip === 'string' ? tip : (tip?.value ?? '');
}

/** The running language client. */
export function lspClient(): LanguageClient {
  const client = vscode.extensions
    .getExtension<ProfilerApi>(EXTENSION_ID)
    ?.exports?.getLspClient?.();
  if (!client?.isRunning()) {
    throw new Error('the language client must be running');
  }
  return client;
}

/** Run one profiler operation over the wire exactly as the library does. */
export async function execute<T>(name: string, params: Record<string, unknown>): Promise<T> {
  return lspClient().sendRequest<T>('workspace/executeCommand', {
    command: lspCommand(name),
    arguments: [params],
  });
}

/** The error a wire call rejects with, or `undefined` when it succeeded. */
export async function executeError(
  name: string,
  params: Record<string, unknown>,
): Promise<{ code: number; message: string } | undefined> {
  try {
    await execute(name, params);
    return undefined;
  } catch (error: unknown) {
    const failure = error as { code?: unknown; message?: unknown };
    return {
      code: typeof failure.code === 'number' ? failure.code : 0,
      message: String(failure.message ?? error),
    };
  }
}

/** How long a fixture may take to answer one stdin command. */
const REPLY_MS = 60_000;

/** A child's stdout as whole lines, handed out in order. */
class LineFeed {
  private buffer = '';
  private readonly lines: string[] = [];
  private readonly waiting: ((line: string | undefined) => void)[] = [];
  private exited = false;

  constructor(child: ChildProcess) {
    child.stdout?.on('data', (chunk: Buffer) => {
      this.buffer += chunk.toString();
      const parts = this.buffer.split(/\r?\n/);
      this.buffer = parts.pop() ?? '';
      for (const line of parts) {
        const waiter = this.waiting.shift();
        if (waiter === undefined) this.lines.push(line);
        else waiter(line);
      }
    });
    child.once('exit', () => {
      this.exited = true;
      for (const resolve of this.waiting.splice(0)) resolve(undefined);
    });
  }

  /** The next line, or a failure naming `what` when the child exits or stays silent. */
  async next(timeoutMs: number, what: string): Promise<string> {
    const queued = this.lines.shift();
    if (queued !== undefined) return queued;
    assert.ok(!this.exited, `${what}: the process already exited`);
    const line = await new Promise<string | undefined>((resolve) => {
      const timer = setTimeout(() => {
        resolve(undefined);
      }, timeoutMs);
      this.waiting.push((value) => {
        clearTimeout(timer);
        resolve(value);
      });
    });
    assert.ok(line !== undefined, `${what}: no reply within ${timeoutMs}ms or the process exited`);
    return line;
  }
}

/** A running fixture; `stop()` closes its stdin so it exits, then kills it. */
export class Target {
  private constructor(
    private readonly child: ChildProcess,
    private readonly feed: LineFeed,
    readonly pid: number,
  ) {}

  static async start(name: string): Promise<Target> {
    const child = spawn(buildFixture(name), [], {
      stdio: ['pipe', 'pipe', 'ignore'],
      env: { ...process.env, SHARPLSP_PROFILE_TARGET_PARENT_PID: String(process.pid) },
    });
    const feed = new LineFeed(child);
    const ready = await feed.next(PROCESS_START_MS, `${name} READY`);
    assert.ok(ready.startsWith('READY'), `${name} must print READY: ${ready}`);
    assert.ok(child.pid !== undefined, 'spawned pid');
    // Let the runtime open its diagnostics endpoint before anyone attaches.
    await new Promise((resolve) => setTimeout(resolve, 800));
    return new Target(child, feed, child.pid);
  }

  /** Send one stdin command and return the one line the fixture answers with. */
  async send(command: string): Promise<string> {
    this.child.stdin?.write(`${command}\n`);
    return this.feed.next(REPLY_MS, `reply to "${command}"`);
  }

  stop(): void {
    this.child.stdin?.end();
    this.child.kill();
  }
}

/** What a suite adds around the shared lifecycle; each runs inside its hook. */
export interface ProfilingSuiteHooks {
  /** After the target starts. */
  readonly started?: () => PromiseLike<unknown>;
  /** Before the target stops: end a session a failed test left running. */
  readonly stopping?: () => PromiseLike<unknown>;
  /** After the target stops: restore what the suite changed. */
  readonly stopped?: () => PromiseLike<unknown>;
}

/** The running fixture of the suite that registered it. */
export interface ProfilingSuite {
  /** The target; asserts it started. */
  readonly target: Target;
}

/**
 * Register the lifecycle every profiler suite shares: activate the extension in a
 * scratch directory and start `fixture`; afterwards stop it, close every editor
 * and remove the directory.
 */
export function profilingSuite(
  prefix: string,
  fixture: string,
  hooks: ProfilingSuiteHooks = {},
): ProfilingSuite {
  let tmpDir = '';
  let running: Target | undefined;
  suiteSetup(async function () {
    this.timeout(ACTIVATION_MS + PROCESS_START_MS);
    ({ tmpDir } = await setupLspTestSuite(prefix));
    running = await Target.start(fixture);
    await hooks.started?.();
  });
  suiteTeardown(async () => {
    await hooks.stopping?.();
    running?.stop();
    await hooks.stopped?.();
    await closeAllEditors();
    teardownLspTestSuite(tmpDir);
  });
  return {
    get target() {
      assert.ok(running, `${fixture} must be running`);
      return running;
    },
  };
}

/** Open `file` so decorations have an editor to land on. */
export async function openSource(file: string): Promise<vscode.TextEditor> {
  const document = await vscode.workspace.openTextDocument(file);
  return vscode.window.showTextDocument(document, { preview: false });
}

/** Poll until `until` accepts `read()`'s value. */
export async function waitFor<T>(
  read: () => T,
  until: (value: T) => boolean,
  timeoutMs: number,
  what: string,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let last = read();
  while (!until(last)) {
    assert.ok(
      Date.now() < deadline,
      `${what} not reached within ${timeoutMs}ms (last: ${JSON.stringify(last)})`,
    );
    await new Promise((resolve) => setTimeout(resolve, 100));
    last = read();
  }
  return last;
}

/** The result of a step direct mode completes; fails on a courier `Evaluate` step. */
export function completed(step: MemoryStep): Extract<MemoryStep, { kind: 'Completed' }>['result'] {
  if (step.kind !== 'Completed') {
    throw new Error(`direct mode completes every step: ${JSON.stringify(step)}`);
  }
  return step.result;
}

/** The value the dashboard embedded for its script as `const <name> = …;`, when it parses. */
export function embedded(html: string, name: string): unknown {
  const marker = `const ${name} = `;
  const at = html.indexOf(marker);
  if (at < 0) return undefined;
  try {
    return JSON.parse(html.slice(at + marker.length, html.indexOf(';\n', at))) as unknown;
  } catch {
    return undefined;
  }
}

/** The suspected leaks the dashboard embedded for its script (`const leaks = [...]`). */
export function embeddedLeaks(html: string): Partial<DashboardLeak>[] {
  return (embedded(html, 'leaks') ?? []) as Partial<DashboardLeak>[];
}

/** Profile `pid` from its processes-panel row; resolves once the session records. */
export async function profileFromRow(pid: number): Promise<void> {
  await vscode.commands.executeCommand(uiCommand('profileProcess'), {
    process: { pid, debuggable: true, runtime: 'dotnet' },
  });
  await waitFor(
    () => profilerStore().profiler.value.cpu,
    (cpu) => cpu === 'active',
    PROCESS_START_MS,
    'CPU session active',
  );
}

/** Run a stop command; resolves once `state` reads idle. */
async function stopAndWait(command: string, state: () => string, timeoutMs: number): Promise<void> {
  await vscode.commands.executeCommand(uiCommand(command));
  await waitFor(state, (value) => value === 'idle', timeoutMs, `${command} reached idle`);
}

/** Stop CPU profiling through the real command; resolves once the session is idle. */
export function stopProfiling(timeoutMs: number): Promise<void> {
  return stopAndWait('profileStop', () => profilerStore().profiler.value.cpu, timeoutMs);
}

/** Stop memory tracking through the real command; resolves once tracking is idle. */
export function stopTracking(): Promise<void> {
  return stopAndWait('memoryStop', () => profilerStore().profiler.value.memory, PROCESS_START_MS);
}

/** Wait until the live UI CPU session reports its first samples (#363). */
export async function waitForFirstSamples(timeoutMs = PROCESS_START_MS): Promise<void> {
  await waitFor(
    () => profilerStore().profiler.value.sampleCount,
    (count) => count > 0,
    timeoutMs,
    'the live session to collect its first samples',
  );
}

/**
 * Profile `pid` from its panel row for `sampleMs`: the live session profiles it
 * and shows in the status bar. Then stop it through the real command.
 */
export async function profileFromRowFor(
  pid: number,
  sampleMs: number,
  stopMs: number,
): Promise<void> {
  await profileFromRow(pid);
  assert.equal(profilerStore().profiler.value.cpuPid, pid, 'the session profiles the target');
  assert.ok(
    profilerStatusText()?.includes('Profiling'),
    `status bar shows the live session: ${profilerStatusText()}`,
  );
  await waitForFirstSamples();
  await new Promise((resolve) => setTimeout(resolve, sampleMs));
  await stopProfiling(stopMs);
}

/** A wire memory session on `pid`, its first snapshot taken. */
export async function snapshotSession(pid: number): Promise<{ memory_session_id: string }> {
  const started = await execute<{ memory_session_id: string }>('memory.start', { pid });
  const session = { memory_session_id: started.memory_session_id };
  completed(await execute<MemoryStep>('memory.snapshot', session));
  return session;
}

/** End a wire memory session; the stop must complete. */
export async function stopMemorySession(session: { memory_session_id: string }): Promise<void> {
  completed(await execute<MemoryStep>('memory.stop', session));
}

/** Poll the memory dashboard until its embedded script lists `min` suspected leaks. */
export async function waitForLeaks(
  min: number,
  timeoutMs: number,
): Promise<Partial<DashboardLeak>[]> {
  return waitFor(
    () => embeddedLeaks(memoryDashboardState()?.html ?? ''),
    (found) => found.length >= min,
    timeoutMs,
    'suspected leaks in the dashboard',
  );
}

/** The retention graph of `typeName` in the session's latest snapshot; its instances are the targets. */
export async function retentionGraph(
  session: { memory_session_id: string },
  typeName: string,
  maxDepth = 6,
  limit = 40,
): Promise<RefGraph> {
  const refs = completed(
    await execute<MemoryStep>('memory.references', {
      ...session,
      type_name: typeName,
      limit,
      max_depth: maxDepth,
    }),
  );
  assert.equal(refs.outcome.kind, 'Refs', 'references answer with a graph');
  const { graph } = refs.outcome as { graph: RefGraph };
  assert.ok(
    graph.nodes.some((node) => node.is_target && node.type_name === typeName),
    `${typeName} instances are target nodes, got types: ${graph.nodes.map((n) => n.type_name).join(', ')}`,
  );
  return graph;
}

/** Write one `sharplsp.profiler.*` setting globally; `undefined` restores its default. */
export async function setProfilerSetting(key: string, value: unknown): Promise<void> {
  await vscode.workspace
    .getConfiguration('sharplsp.profiler')
    .update(key, value, vscode.ConfigurationTarget.Global);
}

/** Start tracking `pid` through the real command; resolves once the store is tracking. */
export async function trackMemory(pid: number): Promise<void> {
  await vscode.commands.executeCommand(uiCommand('memoryStart'), pid);
  await waitFor(
    () => profilerStore().profiler.value.memory,
    (memory) => memory === 'active',
    30_000,
    'memory tracking active',
  );
}

/** Start tracking `pid` through the real command and return the live session id. */
export async function trackedMemorySession(pid: number): Promise<string> {
  await trackMemory(pid);
  const id = activeMemorySession();
  assert.ok(id !== undefined, 'tracking must hold a live memory session');
  return id;
}

/**
 * Start a memory session on `pid` over the wire and return the handle every
 * memory step takes.
 */
export async function startMemorySession(pid: number): Promise<{ memory_session_id: string }> {
  const started = await execute<MemoryStartResult>('memory.start', { pid });
  assert.ok(started.memory_session_id.length > 0, 'a memory session must be minted');
  return { memory_session_id: started.memory_session_id };
}

/**
 * Assert one wire call is refused with exactly `code`, and return the refusal
 * so a caller can keep asserting over the message.
 */
export async function assertWireError(
  name: string,
  params: Record<string, unknown>,
  code: number,
  what: string,
): Promise<{ code: number; message: string }> {
  const error = await executeError(name, params);
  assert.notEqual(error, undefined, `${what}: the call must be refused, not answered`);
  assert.equal(error?.code, code, `${what}: ${error?.message ?? 'no error'}`);
  return error;
}

/**
 * Wait until CPU session `sessionId`'s sampler really runs: its live count
 * shows a finished segment. A fixed sleep after `cpu.start` is no bound on a
 * slow runner's EventPipe attach, so a window timed from the start can hold no
 * samples (#363).
 */
export async function untilSampling(sessionId: string): Promise<void> {
  await pollUntilResult(
    async () =>
      (await execute<ProfileSessionList>('cpu.list', {})).sessions.find(
        (session) => session.session_id === sessionId,
      )?.sample_count ?? 0,
    (count) => count > 0,
    PROCESS_START_MS,
    POLL_INTERVAL_MS,
    `CPU session ${sessionId}'s first samples`,
  );
}

/** Assert the status bar names the live tracking session, as it must while one runs. */
export function assertTrackingInStatusBar(): void {
  const status = memoryStatusText();
  assert.ok(
    status?.includes('tracking') === true,
    `status bar follows the session: ${String(status)}`,
  );
}

/** Assert a no-target warning tells the user to pick a process. */
export function assertPickProcessWarning(warnings: readonly string[]): void {
  assert.ok(
    warnings.some((warning) => warning.includes('Pick a process')),
    `with no target the user is told how to pick one: ${JSON.stringify(warnings)}`,
  );
}
