// The per-suite harness: a built debuggee, a live session, and breakpoints.
//
// Spec: [DEBUG-FEATURES-LAUNCH], [DEBUG-FEATURES-LAUNCH-OUTPUT],
// [DEBUG-FEATURES-BREAKPOINTS], [DEBUG-ARCHITECTURE-NETCOREDBG].
//
// The suites in this family are about what happens ONCE a session is running, so
// they hand `startDebugging` a complete, explicit configuration rather than
// leaning on the F5 resolver — target resolution has its own suites
// (run-debug-target, run-debug-build, run-debug-commands) and duplicating it
// here would make a stepping failure look like a resolver failure.
//
// Nothing in this file skips. [DEBUG-ARCHITECTURE-NETCOREDBG] requires the VSIX
// to bundle a netcoredbg for every platform in its matrix, so "no debugger
// installed" is a FAILURE of the shipped product, not a reason to report green.
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { DapRecorder, type StopRecord } from './debug-dap-kit';
import { assertStoppedAt, topFrame, type Frame } from './debug-drive-kit';
import { DEBUG_SESSION_MS, DEBUG_TEST_MS, FIXTURE_BUILD_MS, SETTLE_MS } from './test-timeouts';
import {
  MODE,
  writeCSharpStepTarget,
  writeFSharpStepTarget,
  type DebugFixture,
} from './debug-fixture-programs';
import {
  DEBUG_TYPE_ID,
  DebugSessionRecorder,
  fakeFolder,
  liveActiveSession,
  stopAnyDebugSession,
} from './run-debug-kit';
import { buildProject, isolateFromRepoMsbuild } from './run-debug-fixtures';
import {
  closeAllEditors,
  pollUntilResult,
  removeDirRecursive,
  requireWorkspaceRoot,
  sleep,
} from './test-helpers';
import { installUiStubs, type UiStubs } from './ui-stubs';

/** Which debuggee a suite drives. F# is never the reduced case. */
export type Language = 'csharp' | 'fsharp';

/** Everything a test in this family needs, rebuilt per test where cheap. */
export interface Debuggee {
  readonly fixture: DebugFixture;
  readonly folder: vscode.WorkspaceFolder;
  readonly recorder: DapRecorder;
  readonly stubs: UiStubs;
  readonly sessions: DebugSessionRecorder;
}

/** The launch attributes a case varies. Every one is in the declared schema. */
export interface LaunchOptions {
  /** `argv[0]`, selecting which branch of the debuggee runs. */
  readonly mode?: string;
  /** `stopAtEntry` — declared in `configurationAttributes.launch.properties`. */
  readonly stopAtEntry?: boolean;
  /** `justMyCode` — [DEBUG-FEATURES-STEPPING] "Just My Code", P1. */
  readonly justMyCode?: boolean;
  /** Ctrl/Cmd+F5 semantics: run the session with breakpoints disarmed. */
  readonly noDebug?: boolean;
  /** `env` — [DEBUG-FEATURES-LAUNCH] "Launch with environment variables", P1. */
  readonly env?: Readonly<Record<string, string>>;
  /** Anything else a single case needs to prove, merged last. */
  readonly extra?: Readonly<Record<string, unknown>>;
}

/**
 * The launch configuration every suite in this family starts from.
 *
 * `console` is pinned to `internalConsole` so the debuggee's stdout arrives as
 * DAP `output` events and can be asserted. [DEBUG-FEATURES-LAUNCH-OUTPUT] makes
 * `integratedTerminal` the DEFAULT — that default is asserted where it belongs,
 * in the manifest suite — but a terminal has no read-back API, so a test that
 * used it could assert nothing about what the program printed.
 */
export function launchConfigFor(
  fixture: DebugFixture,
  options: LaunchOptions = {},
): vscode.DebugConfiguration {
  return {
    type: DEBUG_TYPE_ID,
    request: 'launch',
    name: `Debug ${fixture.assemblyName}`,
    program: fixture.dll,
    args: [options.mode ?? MODE.plain],
    cwd: fixture.dir,
    env: { ...(options.env ?? {}) },
    console: 'internalConsole',
    stopAtEntry: options.stopAtEntry ?? false,
    justMyCode: options.justMyCode ?? true,
    ...(options.extra ?? {}),
  };
}

/** A `SourceBreakpoint` on the statement `anchor` addresses. */
export function breakpointAt(
  fixture: DebugFixture,
  anchor: string,
  extras: {
    condition?: string;
    hitCondition?: string;
    logMessage?: string;
    enabled?: boolean;
  } = {},
): vscode.SourceBreakpoint {
  const location = new vscode.Location(fixture.uri, fixture.source.position(anchor));
  return new vscode.SourceBreakpoint(
    location,
    extras.enabled ?? true,
    extras.condition,
    extras.hitCondition,
    extras.logMessage,
  );
}

/** Arm breakpoints on each anchor and return them in the order given. */
export function armBreakpoints(
  fixture: DebugFixture,
  ...anchors: readonly string[]
): vscode.SourceBreakpoint[] {
  const breakpoints = anchors.map((anchor) => breakpointAt(fixture, anchor));
  vscode.debug.addBreakpoints(breakpoints);
  return breakpoints;
}

/**
 * Resolve once the Breakpoints view holds `count` entries, or at `SETTLE_MS`.
 *
 * VS Code's own run to cursor puts its temporary breakpoint in the view and
 * removes it when the RENDERER sees the session stop, after the adapter's
 * `stopped` has already reached this host. A synchronous read races that
 * removal; the caller's assertion still fails if the entry is never removed.
 */
export async function settleBreakpointCount(count: number): Promise<void> {
  if (vscode.debug.breakpoints.length === count) return;
  let listener: vscode.Disposable | undefined;
  const settled = new Promise<void>((resolve) => {
    listener = vscode.debug.onDidChangeBreakpoints(() => {
      if (vscode.debug.breakpoints.length === count) resolve();
    });
  });
  await Promise.race([settled, sleep(SETTLE_MS)]);
  listener?.dispose();
}

/** Remove every breakpoint in the workbench. Leaking one poisons the next test. */
export function clearAllBreakpoints(): void {
  vscode.debug.removeBreakpoints([...vscode.debug.breakpoints]);
  assert.deepStrictEqual(
    vscode.debug.breakpoints.map((breakpoint) => breakpoint.id),
    [],
    'the workbench must forget every breakpoint between tests',
  );
}

/**
 * Start the session and prove it really started.
 *
 * `startDebugging` resolving `false` is how VS Code reports "no adapter", "the
 * program does not exist" and "a provider cancelled" alike, and
 * [DEBUG-FEATURES-LAUNCH-NODEBUG] rule 4 requires that value to be observed
 * rather than discarded — so it is asserted here, with the reason named.
 */
export async function startDebuggee(
  debuggee: Debuggee,
  options: LaunchOptions = {},
): Promise<vscode.DebugSession> {
  const config = launchConfigFor(debuggee.fixture, options);
  assert.ok(fs.existsSync(String(config['program'])), missingProgram(config));
  // Armed BEFORE the launch: the session this launch starts, never the
  // previous test's, which a slow runner may not have retired yet (#645).
  const sessions = new DebugSessionRecorder();
  try {
    const started = await vscode.debug.startDebugging(debuggee.folder, config, {
      noDebug: options.noDebug ?? false,
    });
    assert.ok(started, refusedLaunch(debuggee));
    return await waitForSession(sessions);
  } finally {
    sessions.dispose();
  }
}

/**
 * Arm `anchors`, launch, and wait for the first stop: the opening almost every
 * test in this family shares. The stop is asserted, not assumed.
 */
export async function runToFirstStop(
  debuggee: Debuggee,
  anchors: string | readonly string[],
  options: LaunchOptions = {},
): Promise<{ session: vscode.DebugSession; stop: StopRecord }> {
  armBreakpoints(debuggee.fixture, ...[anchors].flat());
  const session = await startDebuggee(debuggee, options);
  const [stop] = await debuggee.recorder.waitForStops(1);
  assert.ok(stop, `the debuggee must stop at ${[anchors].flat().join(', ')}`);
  return { session, stop };
}

/** {@link runToFirstStop}, plus the frame execution stopped in. */
export async function runToFirstFrame(
  debuggee: Debuggee,
  anchors: string | readonly string[],
  options: LaunchOptions = {},
): Promise<{ session: vscode.DebugSession; stop: StopRecord; frame: Frame }> {
  const { session, stop } = await runToFirstStop(debuggee, anchors, options);
  return { session, stop, frame: await topFrame(session, stop.threadId) };
}

/**
 * {@link runToFirstFrame}, asserting the frame is the FIRST anchor's statement
 * inside `method` of the fixture source.
 */
export async function stopInFrame(
  debuggee: Debuggee,
  anchors: string | readonly string[],
  method: string,
  why: string,
  options: LaunchOptions = {},
): Promise<{ session: vscode.DebugSession; stop: StopRecord; frame: Frame }> {
  const landed = await runToFirstFrame(debuggee, anchors, options);
  assertStoppedAt(landed.frame, debuggee.fixture, [anchors].flat()[0] ?? '', method, why);
  return landed;
}

/** A test in this family: the debug timeout, with the per-test harness handed in. */
export function debugTest(
  title: string,
  debuggee: () => Debuggee,
  body: (harness: Debuggee) => Promise<void>,
): void {
  test(title, async function () {
    this.timeout(DEBUG_TEST_MS);
    await body(debuggee());
  });
}

/** The message a missing build produces — a fixture bug, not a product bug. */
function missingProgram(config: vscode.DebugConfiguration): string {
  return `the fixture build must have produced ${String(config['program'])} before a launch`;
}

/** The message a refused launch produces, naming what the product must ship. */
function refusedLaunch(debuggee: Debuggee): string {
  return (
    `vscode.debug.startDebugging refused to launch ${debuggee.fixture.assemblyName}. ` +
    '[DEBUG-ARCHITECTURE-NETCOREDBG] requires the VSIX to bundle the pinned netcoredbg fork release for ' +
    'every platform in its matrix and [DEBUG-ADAPTER-NETCOREDBG] makes it the Phase Four ' +
    'adapter, so a refusal here means the shipped extension cannot debug at all on this host. ' +
    `Adapter errors seen: ${JSON.stringify(debuggee.recorder.errors)}`
  );
}

/** Wait for the session of the shipped type that this launch started. */
async function waitForSession(sessions: DebugSessionRecorder): Promise<vscode.DebugSession> {
  const session = await pollUntilResult(
    async () => sessions.liveOurs[0],
    (current) => current?.type === DEBUG_TYPE_ID,
    DEBUG_SESSION_MS,
    50,
  );
  assert.ok(session, 'a started launch must leave an active debug session');
  assert.strictEqual(session.type, DEBUG_TYPE_ID, 'the active session must be the SharpLsp one');
  return session;
}

/** Stop the session and wait for the workbench to forget it. */
export async function stopDebuggee(): Promise<void> {
  await stopAnyDebugSession();
  // Only reached once the terminate event has already fired, so the workbench
  // clears the active session in milliseconds, or keeps naming one that has
  // already ended, which counts as cleared (`liveActiveSession`, #675).
  // `SETTLE_MS` is the tier for a wait the workbench owns rather than a command
  // round trip, and it keeps this pair of waits inside the teardown ceiling above.
  await pollUntilResult(
    async () => liveActiveSession(),
    (session) => session === undefined,
    SETTLE_MS,
    50,
  );
}

/** Release test-owned state even when Stop or breakpoint cleanup fails. */
async function cleanupDebugTest(active: ArmedRecorders): Promise<void> {
  try {
    await stopDebuggee();
  } finally {
    try {
      clearAllBreakpoints();
    } finally {
      active.sessions.dispose();
      active.recorder.dispose();
      active.stubs.restore();
      await closeAllEditors();
    }
  }
}

/** Write and build the debuggee for `language` under `scratchDir`. */
async function materialise(scratchDir: string, language: Language): Promise<DebugFixture> {
  isolateFromRepoMsbuild(scratchDir);
  const dir = path.join(scratchDir, language === 'fsharp' ? 'FsStepTarget' : 'StepTarget');
  const fixture = language === 'fsharp' ? writeFSharpStepTarget(dir) : writeCSharpStepTarget(dir);
  await buildProject(fixture);
  assert.ok(fs.existsSync(fixture.dll), `the debuggee must build to ${fixture.dll}`);
  return fixture;
}

/**
 * Register the mocha hooks every suite in this family shares and hand back an
 * accessor for the current test's harness.
 *
 * The scratch tree lives INSIDE the opened workspace folder: a session started
 * against a temp directory has no `workspaceFolder`, which is a different and
 * separately specified refusal path.
 */
export function useDebuggee(prefix: string, language: Language): () => Debuggee {
  let fixture: DebugFixture;
  let scratchDir: string;

  suiteSetup(async function () {
    this.timeout(FIXTURE_BUILD_MS);
    scratchDir = fs.mkdtempSync(path.join(requireWorkspaceRoot(), prefix));
    fixture = await materialise(scratchDir, language);
  });

  suiteTeardown(() => {
    removeDirRecursive(scratchDir);
  });

  return useArmedRecorders(
    () => ({ fixture, folder: fakeFolder(requireWorkspaceRoot()) }),
    'debuggee',
  );
}

/**
 * Assert the adapter BOUND each armed breakpoint to the line it was set on.
 *
 * A `verified: false` breakpoint is the silent failure mode of debugging: the
 * gutter shows a hollow marker, the program runs straight past, and nothing is
 * reported. A breakpoint the adapter silently SLID to another line is worse —
 * it stops, so the session looks healthy, while the user is inspecting state
 * from a statement they did not choose.
 */
export function assertBreakpointsBound(
  recorder: DapRecorder,
  fixture: DebugFixture,
  anchors: readonly string[],
  why: string,
): void {
  assertBoundAtLines(
    recorder,
    anchors.map((anchor) => fixture.source.dapLine(anchor)),
    why,
  );
}

/**
 * The same contract addressed by 1-based DAP LINE rather than by fixture anchor,
 * for a source that is not a {@link DebugFixture} — a test project's own file, say.
 */
export function assertBoundAtLines(
  recorder: DapRecorder,
  lines: readonly number[],
  why: string,
): void {
  const responses = recorder.responses('setBreakpoints');
  assert.ok(responses.length > 0, `${why}: the workbench must send \`setBreakpoints\``);
  const bound = lastBoundBreakpoints(responses);
  assert.strictEqual(bound.length, lines.length, `${why}: one bound breakpoint per armed line`);

  // [DEBUG-FEATURES-BREAKPOINTS-VERIFY]: a breakpoint armed before its module is
  // loaded answers `verified: false` and verifies later by a `breakpoint` event.
  // The EFFECTIVE state is the response merged with those events; asserting the
  // response alone tests the adapter's scheduling, not whether it bound.
  const verifiedLater = new Set(
    recorder
      .events('breakpoint')
      .filter((event) => event.body['breakpoint']?.verified === true)
      .map((event) => Number(event.body['breakpoint']?.id)),
  );
  const effective = bound.map(
    (entry) => entry['verified'] === true || verifiedLater.has(Number(entry['id'])),
  );
  assert.deepStrictEqual(
    effective,
    lines.map(() => true),
    `${why}: every breakpoint must verify, in the response or by a later ` +
      `\`breakpoint\` event; unverified ones never stop the debuggee`,
  );
  // Compared as a SET. DAP answers `setBreakpoints` in the order of the
  // request, and the request is the WORKBENCH's breakpoint list — which it
  // keeps sorted by line, not in the order a caller happened to arm them. The
  // claim here is that every armed line came back bound to itself, and nothing
  // drifted to a neighbouring line.
  const ascending = (left: number, right: number): number => left - right;
  assert.deepStrictEqual(
    bound.map((entry) => Number(entry['line'])).sort(ascending),
    [...lines].sort(ascending),
    `${why}: a bound breakpoint must stay on the line the user set it on`,
  );
}

/** The `breakpoints` array of the most recent `setBreakpoints` response. */
function lastBoundBreakpoints(
  responses: readonly { body: Record<string, any> }[],
): Record<string, any>[] {
  const body = responses[responses.length - 1]?.body ?? {};
  const bound: unknown = body['breakpoints'];
  assert.ok(Array.isArray(bound), '`setBreakpoints` must answer with a breakpoints array');
  return bound as Record<string, any>[];
}

/**
 * Assert the debuggee ran to completion and reported the exit code.
 *
 * DAP separates `exited` (the debuggee process ended, carrying `exitCode`) from
 * `terminated` (the debug session ended). A session that reports one without the
 * other leaves the workbench either showing a dead session or losing the exit
 * code the user needs.
 */
export async function assertRanToCompletion(
  recorder: DapRecorder,
  expectedExitCode: number,
  why: string,
): Promise<void> {
  const exited = await recorder.waitForEvents('exited', 1);
  assert.strictEqual(
    Number(exited[0]?.body['exitCode']),
    expectedExitCode,
    `${why}: the debuggee must exit ${String(expectedExitCode)}`,
  );
  const terminated = await recorder.waitForEvents('terminated', 1);
  assert.ok(terminated.length >= 1, `${why}: the session must report termination`);
}

/** Every user-visible refusal the extension issued while a case ran. */
export function refusalsOf(stubs: UiStubs): string[] {
  return [...stubs.log.errorMessages, ...stubs.log.warningMessages];
}

/** Assert a healthy session: no refusal toast, no adapter transport error. */
export function assertCleanSession(debuggee: Debuggee, why: string): void {
  assert.deepStrictEqual(refusalsOf(debuggee.stubs), [], `${why}: a working session warns nobody`);
  assert.deepStrictEqual(
    debuggee.recorder.errors,
    [],
    `${why}: the DAP transport must not error; [DEBUG-ARCHITECTURE-ROUTER] makes adapter ` +
      'lifecycle the host’s responsibility, and a transport error is a lost session',
  );
  assert.deepStrictEqual(debuggee.stubs.log.infoMessages, [], `${why}: and shows no info toast`);
}

/** The recorders every debug suite arms fresh for each test. */
export interface ArmedRecorders {
  readonly recorder: DapRecorder;
  readonly sessions: DebugSessionRecorder;
  readonly stubs: UiStubs;
}

/**
 * Arm a fresh DapRecorder, DebugSessionRecorder and UI stubs around every
 * test, beside what `extra` adds, and hand back an accessor for them. The
 * teardown order is the contract: stop the debuggee BEFORE the recorders are
 * disposed, or the stop's own traffic lands on a disposed listener and the next
 * test starts with a live session still attached.
 */
export function useArmedRecorders<T extends object>(
  extra: () => T,
  what: string,
): () => T & ArmedRecorders {
  let current: (T & ArmedRecorders) | undefined;
  setup(() => {
    clearAllBreakpoints();
    const armed = { recorder: new DapRecorder(), stubs: installUiStubs() };
    current = { ...extra(), ...armed, sessions: new DebugSessionRecorder() };
  });
  teardown(async function () {
    // Awaits stopAnyDebugSession's DEBUG_SESSION_MS poll; the ceiling must sit
    // above it so the poll's own message wins ([DIST-CI-VSIX-SHARDS-TIMEOUTS]).
    this.timeout(DEBUG_SESSION_MS + 5_000);
    const active = current;
    current = undefined;
    if (active === undefined) return;
    await cleanupDebugTest(active);
  });
  return () => {
    assert.ok(current, `the ${what} harness must be created in setup`);
    return current;
  };
}
