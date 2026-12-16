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
import type { DotnetHooks } from '../../dotnet-process';
import { isProcessAlive } from '../../attach-target.js';
import { liveApp } from './app-kit';
import { killSpawned, startAliveOutside } from './debug-attach-kit';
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

/** What VSTest prints for a test host that waits on `pid`. */
const waiting = (pid: number): string => `Process Id: ${String(pid)}, Name: dotnet\n`;

/** A runner that plays `hooks` as its test run does, and ends only when aborted. */
function runner(play: (hooks: DotnetHooks) => void, finished: string[]): TestDebugHost {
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
        play(options.hooks ?? {});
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
        const host = runner((hooks) => hooks.onOutput?.(waiting(pid)), finished);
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
          async () => isProcessAlive(pid),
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

  // A filter the adapter refuses is run again without it, by a SECOND
  // `dotnet test` whose host waits like the first. The first host is gone by
  // then, but its session was left to notice: it could outlive the host that ran
  // the test, and its late end could read as the user's Stop. The first host
  // stays up here, so only the run itself can end its session in time.
  test("a second invocation ends the first one's session before its own host is attached", async function () {
    this.timeout(DEBUG_TEST_MS);
    const app = await liveApp();
    const { fixture } = debuggee();
    const first = await startAliveOutside(fixture, 'the first invocation waits');
    const second = await startAliveOutside(fixture, 'the second invocation waits');
    const order: string[] = [];
    const named = (session: vscode.DebugSession): string =>
      Number(session.configuration['processId']) === first.pid ? 'first' : 'second';
    const watches = [
      vscode.debug.onDidStartDebugSession((session) => order.push(`${named(session)} started`)),
      vscode.debug.onDidTerminateDebugSession((session) => order.push(`${named(session)} ended`)),
    ];
    const token = new vscode.CancellationTokenSource();
    const finished: string[] = [];
    const item = controller.createTestItem('Ns.T.Retried', 'Retried');
    controller.items.replace([item]);
    const run = controller.createTestRun(new vscode.TestRunRequest([item]));
    let hooks: DotnetHooks = {};
    try {
      const host = runner((given) => {
        hooks = given;
        given.onStart?.(1);
        given.onOutput?.(waiting(first.pid));
      }, finished);
      await debugSelectedTests(app, host, run, [item], token.token, fixture.dir);
      assert.deepEqual(order, ['first started'], 'the first host is attached');

      // The refused invocation has exited; its retry starts and its host waits.
      hooks.onStart?.(2);
      hooks.onOutput?.(waiting(second.pid));
      const steps = await pollUntilResult(
        async () => [...order],
        (seen) => seen.includes('second started'),
        PROCESS_START_MS,
      );
      assert.deepEqual(steps, ['first started', 'first ended', 'second started']);
      assert.deepEqual(finished, [], 'ending the first session did not stop the run');
      eq(app.debugRouters.peek().size, 1, 'one router is left, the second one');

      token.cancel();
      const ended = await pollUntilResult(
        async () => order.length,
        (count) => count === 4,
        PROCESS_START_MS,
      );
      eq(ended, 4, 'the second session ended with the run');
      eq(order[3], 'second ended', 'and the first one ended only once');
      assert.deepEqual(finished, ['aborted Ns.T.Retried'], 'the run reported once');
      eq(liveActiveSession(), undefined, 'nothing is left in the debug toolbar');
    } finally {
      token.cancel();
      for (const watch of watches) watch.dispose();
      token.dispose();
    }
  });
});
