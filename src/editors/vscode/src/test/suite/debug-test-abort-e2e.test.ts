// Every way to abort a test debug run ends the debug session the run attached.
//
// Closing the run's terminal kills `dotnet test`, and the session was left to
// notice by itself. On a Linux runner netcoredbg never did: the session, its
// router and its adapter all outlived the run. The runner here leaves its host
// RUNNING through the abort, so only the run itself can end the session.
// Implements [DEBUG-FEATURES-TESTS] rule 5 and [DIST-CI-VSIX-LEAKS].
import * as assert from 'node:assert/strict';
import * as vscode from 'vscode';
import { TEST_DEBUG_TERMINAL_NAME, debugSelectedTests, type TestDebugHost } from '../../test-debug';
import { liveApp } from './app-kit';
import { isAlive, killSpawned, startAliveOutside } from './debug-attach-kit';
import { useDebuggee } from './debug-suite-kit';
import { assertNoTerminalLeft } from './debug-test-kit';
import { DebugSessionRecorder, liveActiveSession } from './run-debug-kit';
import { eq, pollUntilResult, requireAt } from './test-helpers';
import { DEBUG_TEST_MS, PROCESS_START_MS, SETTLE_MS } from './test-timeouts';

/** The gestures that abort a run, each without touching the debug toolbar. */
const GESTURES: Readonly<Record<string, (token: vscode.CancellationTokenSource) => void>> = {
  'closing its terminal': () => {
    const terminal = vscode.window.terminals.find((each) => each.name === TEST_DEBUG_TERMINAL_NAME);
    assert.ok(terminal, 'the run shows its output in a terminal');
    terminal.dispose();
  },
  'cancelling the run': (token) => {
    token.cancel();
  },
};

/** A runner whose one test host is `pid`, which an abort does not reach. */
function hostAnnouncing(pid: number, finished: string[]): TestDebugHost {
  return {
    enqueue: async (work) => await work(),
    runSelection: async (ids, _cwd, options) =>
      await new Promise((resolve) => {
        options.signal?.addEventListener('abort', () => {
          resolve({
            results: new Map(),
            summary: undefined,
            failure: `aborted ${ids.join()}`,
            runInfos: [],
            retriedUnfiltered: false,
            killed: true,
            durationMs: 0,
            output: '',
          });
        });
        options.hooks?.onOutput?.(`Process Id: ${String(pid)}, Name: dotnet\n`);
      }),
    finish: (_run, _tests, outcome) => {
      finished.push(outcome.failure ?? '');
    },
  };
}

suite('Test debug — an aborted run ends its debug session', () => {
  const debuggee = useDebuggee('debug-test-abort-', 'csharp');
  let controller: vscode.TestController;

  suiteSetup(() => {
    controller = vscode.tests.createTestController('debug-test-abort', 'Debug test abort');
  });

  suiteTeardown(() => {
    controller.dispose();
  });

  teardown(async function () {
    this.timeout(DEBUG_TEST_MS);
    await killSpawned();
  });

  for (const [gesture, abort] of Object.entries(GESTURES)) {
    test(`${gesture} ends the session although its host is still running`, async function () {
      this.timeout(DEBUG_TEST_MS);
      const app = await liveApp();
      const { fixture } = debuggee();
      const { pid, output } = await startAliveOutside(
        fixture,
        'a test host waits for its debugger',
      );
      const sessions = new DebugSessionRecorder();
      const token = new vscode.CancellationTokenSource();
      const finished: string[] = [];
      const item = controller.createTestItem('Ns.T.Waits', 'Waits');
      controller.items.replace([item]);
      const run = controller.createTestRun(new vscode.TestRunRequest([item]));
      try {
        const host = hostAnnouncing(pid, finished);
        const flow = debugSelectedTests(app, host, run, [item], token.token, fixture.dir);
        await flow;
        const session = requireAt(sessions.liveOurs, 0, 'the run attached its host');
        eq(Number(session.configuration['processId']), pid, 'and aimed at the waiting host');
        eq(app.debugRouters.peek().size, 1, 'one router serves it');

        abort(token);

        const held = await pollUntilResult(
          async () => sessions.liveOurs.length + app.debugRouters.peek().size,
          (count) => count === 0,
          PROCESS_START_MS,
        );
        eq(held, 0, 'the session and its router ended with the run');
        assert.deepEqual(sessions.terminated, [session.id], 'that session, exactly once');
        eq(liveActiveSession(), undefined, 'nothing is left in the debug toolbar');
        assert.ok(!output().includes('done wait'), 'and did not wait for its host to run out');
        const alive = await pollUntilResult(
          async () => isAlive(pid),
          (running) => !running,
          SETTLE_MS,
        );
        eq(alive, false, 'the waiting host was terminated with its session');
        assert.deepEqual(finished, ['aborted Ns.T.Waits'], 'the run reported once');
        await assertNoTerminalLeft(TEST_DEBUG_TERMINAL_NAME, 'the run closed its terminal');
      } finally {
        sessions.dispose();
        token.dispose();
      }
    });
  }
});
