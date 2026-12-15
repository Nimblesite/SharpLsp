// Driving and observing RUN and DEBUG from the extension host.
//
// Spec: [DEBUG-FEATURES-LAUNCH-NOCONFIG], [DEBUG-FEATURES-LAUNCH-NODEBUG],
// [DEBUG-FEATURES-LAUNCH-CONTRIBUTIONS].
//
// Two rules shape everything here:
//
//  1. A test may only IMPORT identifiers that exist today. Commands that the
//     run/debug work still has to add are referenced as literal id strings —
//     that compiles now and fails at runtime, which is the point.
//  2. A resolved `executeCommand` promise proves nothing: the desktop host
//     swallows errors inside command handlers, and `startDebugging` is fired
//     and discarded today. So every assertion is made against something the
//     workbench itself reports — a session event, a task process event, a
//     terminal, or the extension's own manifest.
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { findNetcoredbg, getNetcoredbgCandidates, SharpLspLaunchProvider } from '../../debug.js';
import { getErrorMessage } from '../../utils';
import { EXTENSION_ID, eq, pollUntilResult, sleep } from './test-helpers';
import { DEBUG_SESSION_MS, QUIET_MS } from './test-timeouts';
import type { App } from '../../app.js';

/** Registered by the extension today. */
export const CMD_DEBUG_PROGRAM = 'sharplsp.debugProgram';

/**
 * NOT registered today — [DEBUG-FEATURES-LAUNCH-CONTRIBUTIONS] requires it.
 * Deliberately a literal, never an import: importing a constant that does not
 * exist would break the build instead of failing the test.
 */
export const CMD_RUN_PROGRAM = 'sharplsp.runProgram';

/** VS Code's own F5 handler. */
export const CMD_VSCODE_DEBUG_START = 'workbench.action.debug.start';

/** VS Code's own Ctrl/Cmd+F5 handler — `debug.start` with `noDebug: true`. */
export const CMD_VSCODE_DEBUG_RUN = 'workbench.action.debug.run';

/** The shipped debugger type, from package.json and constants.ts alike. */
export const DEBUG_TYPE_ID = 'sharplsp-coreclr';

/**
 * A `WorkspaceFolder` rooted at `root`, for direct provider calls.
 *
 * Real folders come from `vscode.workspace.workspaceFolders`; a provider,
 * factory or `startDebugging` call that must be pointed at a scratch tree needs
 * one built by hand, and this is the single builder for it.
 */
export function fakeFolder(root: string, index = 0): vscode.WorkspaceFolder {
  return { uri: vscode.Uri.file(root), name: path.basename(root), index };
}

/**
 * The configuration VS Code hands a provider on F5 with no launch.json.
 *
 * `DebugConfiguration` declares `type`/`name`/`request` as non-optional
 * `string`, which is a lie on this path — VS Code builds the object with
 * `Object.create(null)` and it arrives with those keys ABSENT. The cast is what
 * lets a test express the real shape the typings forbid.
 */
export function emptyF5Config(): vscode.DebugConfiguration {
  return {} as vscode.DebugConfiguration;
}

/** The same shape after JSON transport: keys present, values undefined. */
export function undefinedF5Config(): vscode.DebugConfiguration {
  return {
    type: undefined,
    request: undefined,
    name: undefined,
  } as unknown as vscode.DebugConfiguration;
}

/** The empty-string shape a bare F5 sends. */
export function bareF5Config(): vscode.DebugConfiguration {
  return { type: '', request: '', name: '' };
}

/**
 * The extension's manifest, as VS Code itself parsed it.
 *
 * MERGED, not authored: VS Code folds its own core debug attributes into every
 * `contributes.debuggers` entry it loads, so this object holds `name`, `type`,
 * `request`, `preLaunchTask` and the rest whether or not we declared them. Use
 * {@link authoredPackageJson} to ask what THIS repository actually ships.
 */
export function packageJson(): Record<string, any> {
  const extension = vscode.extensions.getExtension(EXTENSION_ID);
  assert.ok(extension, `${EXTENSION_ID} must be installed in the VSIX host`);
  return extension.packageJSON;
}

/**
 * The manifest as it is authored ON DISK, before VS Code merges anything in.
 *
 * The only way to tell an attribute this repository declares from one core
 * injected at load time — and so the only way to prove we do not re-declare,
 * and thereby misdescribe, an attribute core owns.
 */
export function authoredPackageJson(): Record<string, any> {
  const manifest = path.resolve(__dirname, '../../..', 'package.json');
  assert.ok(fs.existsSync(manifest), `the authored manifest must exist at ${manifest}`);
  return JSON.parse(fs.readFileSync(manifest, 'utf-8'));
}

/** The single `DEBUG_TYPE_ID` entry of a `contributes.debuggers` value. */
function debuggerEntry(debuggers: unknown, notArray: string, missing: string): Record<string, any> {
  assert.ok(Array.isArray(debuggers), notArray);
  const entry = debuggers.find((item) => item?.type === DEBUG_TYPE_ID);
  assert.ok(entry, missing);
  return entry;
}

/** The `configurationAttributes` block exactly as authored on disk. */
export function authoredConfigurationAttributes(): Record<string, any> {
  const debuggers: unknown = authoredPackageJson().contributes?.debuggers;
  const entry = debuggerEntry(
    debuggers,
    'the authored manifest must declare contributes.debuggers',
    `the authored manifest must declare the '${DEBUG_TYPE_ID}' debugger`,
  );
  const attributes: unknown = entry.configurationAttributes;
  assert.ok(attributes, 'the authored debugger must declare configurationAttributes');
  return attributes as Record<string, any>;
}

/** The `contributes` block of the manifest. */
export function contributes(): Record<string, any> {
  const block = packageJson().contributes;
  assert.ok(block, 'the manifest must declare a contributes block');
  return block;
}

/** The single `sharplsp-coreclr` entry of `contributes.debuggers`. */
export function debuggerContribution(): Record<string, any> {
  return debuggerEntry(
    contributes().debuggers,
    'contributes.debuggers must be an array',
    `contributes.debuggers must declare type '${DEBUG_TYPE_ID}'`,
  );
}

/** Menu entries contributed to `menu`, or an empty list when absent. */
export function menuItems(menu: string): Record<string, any>[] {
  const items: unknown = contributes().menus?.[menu];
  return Array.isArray(items) ? items : [];
}

/** The outcome of calling the shipped provider directly. */
export interface ProviderResolution {
  readonly config: vscode.DebugConfiguration | undefined;
  readonly error: string;
}

/**
 * Call the SHIPPED provider directly and report a throw as a value.
 *
 * [DEBUG-FEATURES-LAUNCH-NOCONFIG] rule 2: the provider MUST NOT throw for any
 * input. Catching turns "it threw" into a named assertion failure instead of an
 * unattributed TypeError in the mocha report.
 */
export async function resolveThroughProvider(
  app: App,
  folder: vscode.WorkspaceFolder,
  config: vscode.DebugConfiguration,
): Promise<ProviderResolution> {
  try {
    const resolved = await new SharpLspLaunchProvider(app).resolveDebugConfiguration(
      folder,
      config,
    );
    return { config: resolved ?? undefined, error: '' };
  } catch (error) {
    return { config: undefined, error: error instanceof Error ? error.message : String(error) };
  }
}

/** Focus `file`, then resolve the bare F5 configuration and assert it did not throw. */
export async function focusAndResolve(
  app: App,
  folder: vscode.WorkspaceFolder,
  file: string,
  total: string,
): Promise<vscode.DebugConfiguration | undefined> {
  await focusDocument(file);
  const resolved = await resolveThroughProvider(app, folder, emptyF5Config());
  eq(resolved.error, '', total);
  return resolved.config;
}

/**
 * Assert the debug adapter a session-starting test needs, and name it.
 *
 * A PREMISE, never a `this.skip()`. [DIST-DEBUGGER-BUNDLE] makes netcoredbg a
 * REQUIRED payload of the VSIX, so its absence is a staging regression — exactly
 * the regression these tests exist to catch — and a conditional skip turns that
 * regression green. Resolved through the production `findNetcoredbg`, so the
 * premise is the adapter the launch path will really spawn rather than a second
 * opinion that can drift from it, and the failure names every path searched.
 */
export function assertAdapterAvailable(why: string): string {
  const extension = vscode.extensions.getExtension(EXTENSION_ID);
  assert.ok(extension, `${why}: ${EXTENSION_ID} must be installed in the VSIX host`);
  const searched = getNetcoredbgCandidates(extension.extensionPath);
  const resolved = findNetcoredbg(extension.extensionPath);
  if (resolved === undefined) {
    assert.fail(
      `${why}: [DIST-DEBUGGER-BUNDLE] requires a bundled netcoredbg and none was found. ` +
        `Searched, in order:\n  ${searched.join('\n  ')}`,
    );
  }
  assert.ok(fs.existsSync(resolved), `${why}: the adapter exists at ${resolved}`);
  return resolved;
}

/** One observed debug session and the configuration it was started with. */
export interface ObservedSession {
  readonly id: string;
  readonly type: string;
  readonly name: string;
  readonly configuration: Record<string, any>;
  readonly workspaceFolder: vscode.WorkspaceFolder | undefined;
}

/**
 * Records every debug session that starts and terminates while armed.
 *
 * Arm it BEFORE the interaction: `onDidStartDebugSession` fires only after the
 * adapter's launch round-trip succeeded, so subscribing afterwards races.
 */
export class DebugSessionRecorder {
  private readonly startedSessions: ObservedSession[] = [];
  private readonly terminatedIds: string[] = [];
  private readonly liveSessions: vscode.DebugSession[] = [];
  private readonly subscriptions: vscode.Disposable[] = [];

  constructor() {
    this.subscriptions.push(
      vscode.debug.onDidStartDebugSession((session) => {
        this.liveSessions.push(session);
        this.startedSessions.push({
          id: session.id,
          type: session.type,
          name: session.name,
          configuration: session.configuration,
          workspaceFolder: session.workspaceFolder,
        });
      }),
      vscode.debug.onDidTerminateDebugSession((session) => {
        this.terminatedIds.push(session.id);
        const live = this.liveSessions.findIndex((known) => known.id === session.id);
        if (live >= 0) this.liveSessions.splice(live, 1);
      }),
    );
  }

  /** Every session observed so far, in start order. */
  public get started(): readonly ObservedSession[] {
    return this.startedSessions;
  }

  /** Ids of sessions that have terminated. */
  public get terminated(): readonly string[] {
    return this.terminatedIds;
  }

  /** Live session objects of the SharpLsp debug type, in start order. */
  public get liveOurs(): readonly vscode.DebugSession[] {
    return this.liveSessions.filter((session) => session.type === DEBUG_TYPE_ID);
  }

  /** Sessions of the SharpLsp debug type only, ignoring neighbouring suites. */
  public get ours(): readonly ObservedSession[] {
    return this.startedSessions.filter((session) => session.type === DEBUG_TYPE_ID);
  }

  /** Wait for at least `count` SharpLsp sessions; returns what was observed. */
  public async waitForSessions(
    count = 1,
    timeoutMs = DEBUG_SESSION_MS,
  ): Promise<readonly ObservedSession[]> {
    return pollUntilResult(
      async () => this.ours,
      (sessions) => sessions.length >= count,
      timeoutMs,
      100,
    );
  }

  /** Wait until at least `count` SharpLsp sessions have finished terminating. */
  public async waitForTermination(
    count = 1,
    timeoutMs = DEBUG_SESSION_MS,
  ): Promise<readonly string[]> {
    return pollUntilResult(
      async () => {
        const ourIds = new Set(this.ours.map((session) => session.id));
        return this.terminatedIds.filter((id) => ourIds.has(id));
      },
      (ended) => ended.length >= count,
      timeoutMs,
      50,
      `${String(count)} terminated debug session(s)`,
    );
  }

  /** Settle, then assert no SharpLsp session started. Proves a clean refusal. */
  public async assertNoSession(reason: string, quietMs = QUIET_MS): Promise<void> {
    await sleep(quietMs);
    assert.deepStrictEqual(
      this.ours.map((session) => session.name),
      [],
      `${reason}; sessions seen: ${JSON.stringify(this.ours.map((s) => s.configuration))}`,
    );
  }

  public dispose(): void {
    for (const subscription of this.subscriptions) subscription.dispose();
  }
}

/** Wait for a terminal with `name` to appear. */
export async function waitForTerminal(
  name: string,
  timeoutMs = DEBUG_SESSION_MS,
): Promise<vscode.Terminal | undefined> {
  const terminals = await pollUntilResult(
    async () => vscode.window.terminals,
    (open) => open.some((terminal) => terminal.name === name),
    timeoutMs,
    100,
  );
  return terminals.find((terminal) => terminal.name === name);
}

/** Open `file` and make it the active editor, so target resolution sees it. */
export async function focusDocument(file: string): Promise<vscode.TextEditor> {
  const document = await vscode.workspace.openTextDocument(vscode.Uri.file(file));
  const editor = await vscode.window.showTextDocument(document, { preview: false });
  assert.strictEqual(
    vscode.window.activeTextEditor?.document.uri.fsPath,
    document.uri.fsPath,
    'the fixture document must be the active editor before resolving a target',
  );
  return editor;
}

/**
 * Every debug session that has terminated since the suite loaded, recorded from
 * module load so no teardown can attach its listener too late to see one end.
 */
const terminatedSessionIds = new Set<string>();
vscode.debug.onDidTerminateDebugSession((session) => terminatedSessionIds.add(session.id));

/**
 * The workbench's active session, unless that session has already terminated.
 *
 * VS Code 1.149 can leave `activeDebugSession` naming a session that has ENDED.
 * `handleStop` focuses the stopped frame through `focusStackFrame`, which awaits
 * `openInEditor` and then calls `setFocus` without checking that the session is
 * still alive. A stop that lands inside that await ends the session (its
 * terminate event fires), and the focus then snaps back onto it. The inactive
 * session also stays in the model until a session of the same name replaces it,
 * so `activeDebugSession` keeps returning to it (#675).
 */
export function liveActiveSession(): vscode.DebugSession | undefined {
  const active = vscode.debug.activeDebugSession;
  return active === undefined || terminatedSessionIds.has(active.id) ? undefined : active;
}

/** How long a teardown waits for a stopped session to report its termination. */

/**
 * Stop any session a test started AND wait for the workbench to report it gone.
 *
 * `stopDebugging()` only asks; `onDidTerminateDebugSession` lands afterwards. A
 * teardown that returns before it does leaks the previous test's termination
 * into the NEXT test's recorder, where it reads as "a session this test never
 * started has ended" — a failure with no relationship to the test that reports
 * it. Settling here is what keeps each test's recorders describing only its own
 * sessions. Safe when there is nothing to stop: the wait is skipped entirely.
 */
export async function stopAnyDebugSession(): Promise<void> {
  const active = liveActiveSession();
  if (active === undefined) return;
  try {
    await vscode.debug.stopDebugging();
  } catch {
    // Already gone between the check and the request — still settle below.
  }
  // Tearing a live netcoredbg session down is a DEBUG_SESSION_MS operation,
  // not a command round trip: the adapter has to detach, reap the debuggee
  // and report termination. At COMMAND_MS this gave up early on the CI
  // runners and — before pollUntilResult threw — returned silently, leaving
  // the NEXT test to start against a session that was still alive
  // ([DIST-CI-VSIX-SHARDS-TIMEOUTS]).
  //
  // The session is gone once its terminate event has been seen (recorded since
  // the suite loaded, so a session that ends before this call still counts) or
  // the workbench has moved off it. `activeDebugSession` alone can keep naming a
  // session that has already ended (`liveActiveSession`, #675).
  await pollUntilResult(
    async () => liveActiveSession()?.id !== active.id,
    (done) => done,
    DEBUG_SESSION_MS,
    50,
  ).catch((cause: unknown) => {
    // Name the session the workbench kept, so a recurrence is attributable (#675).
    const kept = vscode.debug.activeDebugSession;
    throw new Error(
      `${getErrorMessage(cause)}; stopped ${active.type} session ${active.id} ` +
        `(terminated: ${String(terminatedSessionIds.has(active.id))}); still active: ` +
        (kept === undefined ? 'none' : `${kept.type} ${kept.id} "${kept.name}"`),
    );
  });
}

/**
 * Invoke a command that may not exist yet and report the outcome instead of
 * throwing, so a test can assert on BOTH the missing-command state today and
 * the real behaviour once the command lands.
 */
export interface CommandOutcome {
  readonly rejected: boolean;
  readonly message: string;
}

export async function invokeCommand(id: string, ...args: unknown[]): Promise<CommandOutcome> {
  try {
    await vscode.commands.executeCommand(id, ...args);
    return { rejected: false, message: '' };
  } catch (error) {
    return { rejected: true, message: error instanceof Error ? error.message : String(error) };
  }
}

/** Assert a command is registered, naming what is missing when it is not. */
export async function assertCommandRegistered(id: string): Promise<void> {
  const commands = await vscode.commands.getCommands(true);
  assert.ok(
    commands.includes(id),
    `'${id}' must be a registered command; registered sharplsp commands: ` +
      commands
        .filter((name) => name.startsWith('sharplsp.'))
        .sort()
        .join(', '),
  );
}

/**
 * A session shaped like the one VS Code hands a `DebugAdapterDescriptorFactory`.
 *
 * Carries the resolved `configuration` and the owning `workspaceFolder`, not
 * just an id — a factory that reads either would see `undefined` against a bare
 * `{ id }` stub and pass for the wrong reason.
 */
export function debugSessionFor(name: string, root: string): vscode.DebugSession {
  return {
    id: `sess-${name}`,
    type: DEBUG_TYPE_ID,
    name,
    workspaceFolder: fakeFolder(root),
    configuration: {
      type: DEBUG_TYPE_ID,
      request: 'launch',
      name,
      program: path.join(root, 'bin', 'Debug', 'net10.0', `${name}.dll`),
      cwd: root,
      justMyCode: true,
    },
  } as unknown as vscode.DebugSession;
}
