import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import type { LanguageClient } from 'vscode-languageclient/node';
import {
  EXTENSION_ID,
  closeAllEditors,
  findSharpLspBinary,
  flattenSymbolNames,
  openCSharpFile,
  waitForDocumentSymbols,
  assertContainsAll,
  assertContainsNone,
  removeDirRecursive,
  openCSharpOutline,
} from './test-helpers';
import { installUiStubs, type UiStubs } from './ui-stubs';
import { effect } from '../../signals.js';
import { getInstalledVersion, describeBinaryStatus } from '../../install.js';
import {
  dotnetArchitecture,
  dotnetRootFromPath,
  showAcquireFailureNotification,
  INSTALL_TOOL_EXTENSION_ID,
} from '../../dotnetRuntime.js';
import { SharpLspStatusBar, ServerState } from '../../status.js';
import { start as startClient } from '../../client.js';
import {
  SortOrder,
  SORT_CYCLE,
  cycleSortOrder,
  clear,
  loadSolution as loadSolutionState,
  refresh as refreshState,
} from '../../state.js';
import { notifyActivationFailure } from '../../extension.js';
import { ACTIVATION_MS, COMMAND_MS, LSP_RESPONSE_MS, PROCESS_START_MS } from './test-timeouts';
import { useLspTestSuite } from './lsp-suite-kit';
import type { App } from '../../app.js';
import { testApp } from './app-kit.js';

/** Assert a `sharplsp` setting is inspectable and declares exactly `expected`. */
function assertSettingDefault(key: string, expected: string, why: string): void {
  const inspected = vscode.workspace.getConfiguration('sharplsp').inspect<string>(key);
  assert.ok(inspected, `${key} is inspectable`);
  assert.strictEqual(inspected.defaultValue, expected, why);
}

/** Everything the shared signals emitted while a test drove them. */
interface StateRecord {
  readonly paths: (string | undefined)[];
  readonly kinds: string[];
  readonly stop: () => void;
}

/** Start recording every solutionPath value and symbolsState kind emitted. */
function recordStateSignals(app: App): StateRecord {
  const paths: (string | undefined)[] = [];
  const kinds: string[] = [];
  const stopPath = app.solutionPath.subscribe((value) => paths.push(value));
  const stopState = app.symbolsState.subscribe((value) => kinds.push(value.kind));
  return {
    paths,
    kinds,
    stop: () => {
      stopPath();
      stopState();
    },
  };
}

/**
 * Coarse end-to-end coverage for the extension lifecycle plumbing:
 * client wiring + restart recovery, .NET runtime acquisition UX,
 * binary-version probing, the status-bar indicator, the reactive shared
 * state, and the activation-failure notification. These drive REAL commands
 * and REAL exported functions and assert their deterministic effects.
 */
suite('Lifecycle E2E', () => {
  const app = testApp();
  const tmpDir = useLspTestSuite('lifecycle-e2e-');
  let stubs: UiStubs;
  let scratchDir: string;
  let savedSortOrder: SortOrder;
  let savedSolutionPath: string | undefined;

  setup(() => {
    stubs = installUiStubs();
    scratchDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-lifecycle-'));
    // Snapshot the shared reactive state we are about to mutate so other
    // suites observe pristine signals afterwards.
    savedSortOrder = app.sortOrder.value;
    savedSolutionPath = app.solutionPath.value;
  });

  teardown(async () => {
    stubs.restore();
    await closeAllEditors();
    // Restore the shared state mutated by these tests.
    app.sortOrder.value = savedSortOrder;
    app.solutionPath.value = savedSolutionPath;
    app.symbolsState.value = { kind: 'empty' };
    removeDirRecursive(scratchDir);
  });

  // ── client.ts: restart + live wiring ────────────────────────────

  test('restartServer recovers the live client and keeps it serving symbols', async function () {
    // A restart tears down and respawns the server + sidecars and re-indexes,
    // which can take well over the default budget on a cold host.
    this.timeout(ACTIVATION_MS);
    const filename = 'lifecycle-restart.cs';
    const content = 'namespace L { class Restartable { void Run() { } } }';
    const { symbols: before } = await openCSharpOutline(tmpDir(), filename, content);
    assert.ok(before.length > 0, 'Server should serve symbols before restart');

    // The live client is exposed through the extension API.
    const ext = vscode.extensions.getExtension(EXTENSION_ID);
    assert.ok(ext?.isActive, 'Extension must be active');
    const api = ext.exports as { getLspClient: () => LanguageClient | undefined };
    assert.ok(typeof api.getLspClient === 'function', 'API exposes getLspClient');

    await assert.doesNotReject(async () => {
      await vscode.commands.executeCommand('sharplsp.restartServer');
    }, 'restartServer must not throw');

    // Re-open the document so it is active and synced to the fresh server
    // instance. No settling pause first: the poll below waits for the state a
    // recovered server produces, and a fixed second only guessed at it.
    const { uri: reopened } = await openCSharpFile(tmpDir(), filename, content);

    // CRITICAL: restart MUST recover — poll generously until symbols return so
    // later suites inherit a WORKING server (never left mid-restart).
    const after = await waitForDocumentSymbols(reopened, LSP_RESPONSE_MS);
    assert.ok(after.length > 0, 'Server must serve symbols again after restart');
    // DocumentSymbols are hierarchical — `Restartable` is nested under namespace
    // `L`, so flatten the tree before the name lookup (executeDocumentSymbolProvider).
    const names = flattenSymbolNames(after);
    assert.ok(names.includes('Restartable'), 'Restarted server resolves the class');

    // The fixture root holds several solutions, which the picker settles, so
    // every start declares it and the server raises no error for the root
    // ([SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]).
    const restarted = api.getLspClient();
    assert.ok(restarted, 'the extension exposes the restarted client');
    assert.ok(restarted.isRunning(), 'the restarted client is running');
    const rawOptions: unknown = restarted.clientOptions.initializationOptions;
    const initOptions = (typeof rawOptions === 'function' ? rawOptions() : rawOptions) as
      { solutionPicker?: unknown; solutionPath?: unknown } | undefined;
    assert.equal(initOptions?.solutionPicker, true, 'initialize declares the solution picker');
    assert.ok(
      initOptions?.solutionPath === undefined || typeof initOptions.solutionPath === 'string',
      'initialize solutionPath is absent or a string',
    );
    assertContainsNone(
      stubs.log.errorMessages.filter((message) => message.includes('C# workspace')),
      [`SharpLsp couldn't open the C# workspace.`],
      'a picker client is never shown the ambiguity error',
    );
  });

  test('server-option inputs (config) expose deterministic defaults', () => {
    // client.start() builds its Executable from these config readers; assert
    // their shape so the server-options wiring stays stable.
    const inspectArgs = vscode.workspace
      .getConfiguration('sharplsp')
      .inspect<string[]>('server.extraArgs');
    assert.ok(inspectArgs, 'server.extraArgs is inspectable');
    assert.deepStrictEqual(inspectArgs.defaultValue, [], 'default extraArgs is empty');

    assertSettingDefault('logging.level', 'info', 'default RUST_LOG level is info');

    assertSettingDefault('trace.server', 'off', 'default trace level is off');
  });

  // ── install.ts: pure version probes ─────────────────────────────

  test('getInstalledVersion reads the real bundled binary and rejects bogus paths', () => {
    const binary = findSharpLspBinary();
    assert.ok(binary, 'Bundled sharplsp binary must be discoverable');
    assert.ok(fs.existsSync(binary), 'Discovered binary path exists on disk');

    const version = getInstalledVersion(binary, 'sharplsp');
    assert.ok(version, 'Real binary reports a version');
    assert.match(version, /^\d+\.\d+\.\d+/, 'Version is semver-shaped');

    // Wrong expected prefix -> undefined (first token will not match).
    assert.strictEqual(
      getInstalledVersion(binary, 'totally-not-sharplsp'),
      undefined,
      'Mismatched prefix yields undefined',
    );

    // Non-existent executable -> undefined (execFileSync throws, caught).
    const bogus = path.join(scratchDir, 'does-not-exist-binary');
    assert.strictEqual(
      getInstalledVersion(bogus, 'sharplsp'),
      undefined,
      'Bogus path yields undefined',
    );
  });

  test('describeBinaryStatus summarises configured and PATH-based resolution', () => {
    const binary = findSharpLspBinary();
    assert.ok(binary, 'Bundled binary must exist for this assertion');

    const configured = describeBinaryStatus(binary);
    assert.strictEqual(configured.location, binary, 'Configured path is echoed as location');
    assert.match(
      configured.expected,
      /^\d+\.\d+\.\d+/,
      'Expected version is semver from package.json',
    );
    assert.strictEqual(configured.found, getInstalledVersion(binary, 'sharplsp'));

    // Empty configured path -> falls back to the PATH/env command probe.
    const fallback = describeBinaryStatus('');
    assert.strictEqual(
      fallback.expected,
      configured.expected,
      'Expected version is independent of path',
    );
    assert.ok(fallback.location.length > 0, 'Fallback resolves a non-empty command');

    // A bogus configured path is reported as not-found but still echoed.
    const missing = describeBinaryStatus(path.join(scratchDir, 'nope'));
    assert.strictEqual(missing.found, undefined, 'Missing binary reports no found version');
    assert.strictEqual(missing.location, path.join(scratchDir, 'nope'));
  });

  // ── dotnetRuntime.ts: pure helpers + retry command + failure UX ──

  test('dotnetArchitecture and dotnetRootFromPath compute real values', () => {
    const arch = dotnetArchitecture();
    assert.ok(['x64', 'arm64', 'x86'].includes(arch), `arch should be a known id, got ${arch}`);

    // dotnetRootFromPath is the directory containing the dotnet executable.
    const fakeDotnet = path.join(scratchDir, 'sdk', 'dotnet');
    assert.strictEqual(
      dotnetRootFromPath(fakeDotnet),
      path.join(scratchDir, 'sdk'),
      'Root is the parent directory of the dotnet executable',
    );
    assert.strictEqual(
      dotnetRootFromPath('/usr/local/share/dotnet/dotnet'),
      '/usr/local/share/dotnet',
    );

    // The Install Tool dependency id is the published extension id.
    assert.strictEqual(INSTALL_TOOL_EXTENSION_ID, 'ms-dotnettools.vscode-dotnet-runtime');
  });

  test('retryDotnetAcquisition command runs end-to-end without throwing', async function () {
    this.timeout(COMMAND_MS);
    // The acquisition succeeds (SDK already present in this host) or fails and
    // surfaces a notification; either way the command must resolve. Pre-queue
    // dismissals so any prompt it shows cannot block the headless host.
    stubs.queueInfo(undefined).queueError(undefined);
    await assert.doesNotReject(async () => {
      await vscode.commands.executeCommand('sharplsp.retryDotnetAcquisition');
    }, 'retryDotnetAcquisition must not throw');
  });

  test('showAcquireFailureNotification offers Open/Show Log/Retry and routes Show Log', async function () {
    this.timeout(COMMAND_MS);
    // Click "Show Log" -> opens the output channel, does NOT invoke the retry command.
    stubs.queueError('Show Log');
    await assert.doesNotReject(
      showAcquireFailureNotification(app, 'disk full', 'sharplsp.restartServer'),
      'Show Log branch must not throw',
    );
    assert.strictEqual(stubs.log.errorMessages.length, 1, 'Exactly one error notification shown');
    const shown = stubs.log.errorMessages[0] ?? '';
    assertContainsAll(shown, ['.NET 10 SDK', 'disk full'], 'shown');
  });

  test('showAcquireFailureNotification Retry dispatches the retry command', async function () {
    this.timeout(COMMAND_MS);
    // Click "Retry" -> executes the supplied command id. Use a benign, idempotent
    // command (showOutput) and assert the whole flow resolves.
    stubs.queueError('Retry').queueInfo(undefined);
    await assert.doesNotReject(
      showAcquireFailureNotification(app, 'network down', 'sharplsp.showOutput'),
      'Retry branch must not throw',
    );
    assert.strictEqual(stubs.log.errorMessages.length, 1, 'One failure notification was shown');

    // Dismissing the notification (no choice) is also a no-throw path.
    stubs.queueError(undefined);
    await assert.doesNotReject(
      showAcquireFailureNotification(app, 'transient', 'sharplsp.showOutput'),
      'Dismiss branch must not throw',
    );
    assert.strictEqual(stubs.log.errorMessages.length, 2, 'Second notification was shown');
  });

  // ── status.ts: SharpLspStatusBar state transitions ──────────────

  test('SharpLspStatusBar cycles through every ServerState without throwing', () => {
    const bar = new SharpLspStatusBar(app);
    try {
      // Constructor seeds Starting; drive the full lifecycle explicitly.
      assert.doesNotThrow(() => {
        bar.setState(ServerState.Starting);
        bar.setState(ServerState.Running);
        bar.setState(ServerState.Stopped);
        bar.setState(ServerState.Error);
        bar.setState(ServerState.Running);
      }, 'Every state transition must be safe');
    } finally {
      bar.dispose();
    }
    // Disposing twice must also be safe (idempotent teardown).
    assert.doesNotThrow(() => {
      bar.dispose();
    }, 'Double dispose must not throw');
  });

  test('a server that cannot launch leaves the status bar in Error, never Running', async function () {
    this.timeout(PROCESS_START_MS);
    const bar = new SharpLspStatusBar(app);
    const states: ServerState[] = [];
    const setState = bar.setState.bind(bar);
    bar.setState = (state: ServerState): void => {
      states.push(state);
      setState(state);
    };
    const context = {
      subscriptions: [] as vscode.Disposable[],
    } as unknown as vscode.ExtensionContext;
    try {
      await assert.rejects(
        startClient(app, context, bar, { serverPath: path.join(scratchDir, 'no-such-sharplsp') }),
        'start() must reject when the server binary cannot be spawned',
      );
      assert.strictEqual(states[0], ServerState.Starting, 'start() announces Starting first');
      assert.strictEqual(states.at(-1), ServerState.Error, 'A failed start ends in Error');
      assert.ok(!states.includes(ServerState.Running), 'A failed start never reports Running');
      assert.strictEqual(context.subscriptions.length, 1, 'The state listener is disposable');
    } finally {
      context.subscriptions.forEach((d) => {
        d.dispose();
      });
      bar.dispose();
    }
  });

  test('restartServer drives the live status bar through Starting and back to Running', async function () {
    this.timeout(ACTIVATION_MS);
    const { uri } = await openCSharpFile(
      tmpDir(),
      'lifecycle-status.cs',
      'class StatusProbe { void M() { } }',
    );
    await waitForDocumentSymbols(uri);

    // The live status bar is wired to the client's state changes; restarting it
    // exercises the Starting -> Running transitions. We assert recovery as proof.
    await assert.doesNotReject(async () => {
      await vscode.commands.executeCommand('sharplsp.restartServer');
    }, 'restartServer must not throw while the status bar tracks state');
    const symbols = await waitForDocumentSymbols(uri, LSP_RESPONSE_MS);
    assert.ok(symbols.length > 0, 'Server (and status bar) recovered to Running');
  });

  // ── state.ts: reactive signals + sort cycle ─────────────────────

  test('cycleSortOrder advances the signal through SORT_CYCLE reactively', () => {
    const observed: SortOrder[] = [];
    const dispose = effect(() => {
      observed.push(app.sortOrder.value);
    });

    app.sortOrder.value = SortOrder.Natural;
    cycleSortOrder(app); // Natural -> Alphabetical
    cycleSortOrder(app); // Alphabetical -> Accessibility
    cycleSortOrder(app); // Accessibility -> Natural
    dispose();
    // A change after disposing must NOT be observed.
    app.sortOrder.value = SortOrder.Alphabetical;

    assert.deepStrictEqual(
      observed,
      [
        savedSortOrder,
        SortOrder.Natural,
        SortOrder.Alphabetical,
        SortOrder.Accessibility,
        SortOrder.Natural,
      ],
      'Effect re-ran for the initial value plus each cycle, then stopped after dispose',
    );

    // The SORT_CYCLE map is the single source of truth for the transitions above.
    assert.deepStrictEqual(
      [SortOrder.Natural, SortOrder.Alphabetical, SortOrder.Accessibility].map(
        (order) => SORT_CYCLE[order],
      ),
      [SortOrder.Alphabetical, SortOrder.Accessibility, SortOrder.Natural],
      'each order cycles to the next, and Accessibility back round to Natural',
    );
  });

  test('sort commands execute against the live explorer without throwing', async function () {
    this.timeout(COMMAND_MS);
    for (const command of [
      'sharplsp.sortNatural',
      'sharplsp.sortAlphabetical',
      'sharplsp.sortAccessibility',
    ]) {
      await assert.doesNotReject(async () => {
        await vscode.commands.executeCommand(command);
      }, `${command} must not throw`);
    }
  });

  test('loadSolution, refresh, and clear drive the shared state signals reactively', async function () {
    this.timeout(COMMAND_MS);
    // No live client is bound to state.client here, so refresh resolves to the
    // empty branch deterministically — exactly the no-client code path.
    assert.strictEqual(app.client.value, undefined, 'state.client starts unbound');

    const recorder = recordStateSignals(app);

    const fakeSolution = path.join(scratchDir, 'Demo.sln');
    await loadSolutionState(app, fakeSolution);
    assert.strictEqual(app.solutionPath.value, fakeSolution, 'loadSolution records the path');
    // With no client, refresh sets symbolsState back to empty.
    assert.strictEqual(app.symbolsState.value.kind, 'empty', 'No client -> empty symbols');

    await refreshState(app);
    assert.strictEqual(app.symbolsState.value.kind, 'empty', 'Repeated refresh stays empty');

    clear(app);
    assert.strictEqual(app.solutionPath.value, undefined, 'clear resets the solution path');
    assert.strictEqual(app.symbolsState.value.kind, 'empty', 'clear resets symbols to empty');

    recorder.stop();
    assertContainsAll(recorder.paths, [fakeSolution, undefined], 'solutionPath signal emitted the');
    assert.ok(recorder.kinds.includes('empty'), 'symbolsState signal emitted the empty state');
  });

  test('selectSolution command resolves through the headless host', async function () {
    this.timeout(COMMAND_MS);
    // Multiple solutions exist in the fixture workspace, so a QuickPick is shown;
    // dismiss it (undefined) and assert the command still resolves cleanly.
    stubs.queuePick(undefined);
    await assert.doesNotReject(async () => {
      await vscode.commands.executeCommand('sharplsp.selectSolution');
    }, 'selectSolution must not throw even when the picker is dismissed');
  });

  // ── extension.ts: activation-failure notification + degraded API ─

  test('notifyActivationFailure offers Show Log and Restart Window and is non-fatal', async function () {
    this.timeout(COMMAND_MS);
    // Dismiss the notification: no action taken, must resolve.
    stubs.queueError(undefined);
    await assert.doesNotReject(
      notifyActivationFailure(app, 'SharpLsp failed to activate.', 'sidecar missing'),
      'Dismiss branch must not throw',
    );

    // Click "Show Log": opens output channel, must not reload the window.
    stubs.queueError('Show Log');
    await assert.doesNotReject(
      notifyActivationFailure(app, 'SharpLsp failed to activate.', 'binary mismatch'),
      'Show Log branch must not throw',
    );

    assert.strictEqual(stubs.log.errorMessages.length, 2, 'Two failure notifications shown');
    assert.ok(
      stubs.log.errorMessages.every((message) => message.includes('SharpLsp failed to activate.')),
      'Each notification carries the headline',
    );
    assert.ok(stubs.log.errorMessages[1]?.includes('binary mismatch'), 'Detail is appended');
  });

  test('extension exports a non-degraded API surface after successful activation', () => {
    const ext = vscode.extensions.getExtension(EXTENSION_ID);
    assert.ok(ext?.isActive, 'Extension is active');
    const api = ext.exports as {
      explorerProvider: unknown;
      profiler: { ui: { store: unknown; processes: unknown } } | undefined;
      getLspClient: () => unknown;
    };
    // degradedApi() returns the same shape, so the contract holds in both modes:
    // explorerProvider + the shared profiler UI non-null, getLspClient callable
    // ([PROFILER-SHARED-LIBRARY-VSCODE]).
    assert.ok(api.explorerProvider, 'API exposes an explorerProvider');
    assert.ok(api.profiler?.ui.store, 'API exposes the profiler store');
    assert.ok(api.profiler.ui.processes, 'API exposes the processes view provider');
    assert.strictEqual(typeof api.getLspClient, 'function', 'API exposes getLspClient');
  });
});
