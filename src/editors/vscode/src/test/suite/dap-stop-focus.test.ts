// Stop pressed while VS Code is still showing the stop it follows.
//
// VS Code focuses a stopped frame only after its editor has opened, and does not
// ask whether the session survived that: a session stopped in between ended
// first, was focused after, and kept the debug toolbar from every later session
// in the window. The router therefore holds the stop request until the focus has
// landed. The workbench's side is scripted here, because the window is a race.
//
// Implements [DEBUG-ARCHITECTURE-ROUTER] "Adapter lifecycle".
import * as vscode from 'vscode';
import { FOCUS_DEADLINE_MS, type WorkbenchFocus } from '../../dap-stop-focus';
import { testApp } from './app-kit.js';
import { BEHAVIOUR, WAIT_MS, type WedgeDriver, useStub } from './dap-stub-kit';
import { deepEq, eq, pollUntilResult, sleep } from './test-helpers';

/** Far longer than the stub takes to answer, far shorter than the gate's own bound. */
const QUIET_MS = 300;

/** A workbench whose focus moves only when the test says so. */
class ScriptedFocus implements WorkbenchFocus {
  public elsewhere = false;
  private readonly watchers = new Set<() => void>();

  public heldElsewhere(): boolean {
    return this.elsewhere;
  }

  public onLanded(landed: () => void): vscode.Disposable {
    this.watchers.add(landed);
    return new vscode.Disposable(() => this.watchers.delete(landed));
  }

  public land(): void {
    for (const landed of this.watchers) landed();
  }

  public get watching(): number {
    return this.watchers.size;
  }
}

suite('Stop pressed while the last stop is still being shown', () => {
  const start = useStub(testApp(), 'sharplsp-stop-focus-');

  /** Run `body` against a session that has just stopped, its frame not focused yet. */
  async function stopped(
    body: (driver: WedgeDriver, focus: ScriptedFocus) => Promise<void>,
  ): Promise<void> {
    const focus = new ScriptedFocus();
    const driver = start(BEHAVIOUR.unknownModuleException, focus);
    try {
      eq((await driver.request('initialize')).success, true, 'the stub is speaking DAP');
      await pollUntilResult(
        async () => driver.events('stopped'),
        (stops) => stops.length === 1,
        WAIT_MS,
        10,
        'the stop to reach the client',
      );
      eq(focus.watching, 1, 'the router follows the focus of its session');
      await body(driver, focus);
    } finally {
      driver.dispose();
    }
    eq(focus.watching, 0, 'a disposed router watches nothing');
  }

  /** The stub has heard of no request to stop, and nothing has ended. */
  function assertHeld(driver: WedgeDriver, why: string): void {
    deepEq(
      driver.commands().filter((c) => c === 'terminate' || c === 'disconnect'),
      [],
      why,
    );
    eq(driver.events('terminated').length, 0, `${why}: the session lives`);
  }

  for (const command of ['terminate', 'disconnect']) {
    test(`${command} waits for the focus, then ends the session`, () =>
      stopped(async (driver, focus) => {
        // Interaction 1 — Stop, while the stopped frame's editor is opening.
        const answer = driver.request(command);
        await sleep(QUIET_MS);
        assertHeld(driver, `${command} is held`);
        eq(driver.answers(command).length, 0, 'and not answered yet');

        // Interaction 2 — the frame takes the focus: the stop goes through at once.
        focus.land();
        eq((await answer).success, true, `${command} is answered`);
        eq((await driver.awaitTerminated()).length, 1, 'the session ended, once');
        eq(driver.commands().filter((c) => c === command).length, 1, 'the adapter heard it once');
      }));
  }

  test('a focus that never lands delays the stop by no more than the bound', () =>
    stopped(async (driver) => {
      const began = Date.now();
      const stop = driver.request('terminate');
      const after = driver.request('threads');
      await sleep(QUIET_MS);
      assertHeld(driver, 'the stop is held');

      eq((await stop).success, true, 'the stop is answered without any focus');
      eq(Date.now() - began >= FOCUS_DEADLINE_MS - 50, true, 'once the bound has passed');
      eq((await after).type, 'response', 'what was sent behind the stop is answered too');
      eq((await driver.awaitTerminated()).length, 1, 'and the session ended');
    }));

  test('a stop is not held once its frame is on show, resumed past, or focused elsewhere', async () => {
    const releases: Record<string, (d: WedgeDriver, f: ScriptedFocus) => Promise<void>> = {
      'the frame already has the focus': async (_, focus) => {
        focus.land();
      },
      'the debuggee was resumed': async (driver) => {
        eq((await driver.request('continue', { threadId: 7 })).success, true, 'resumed');
      },
      'another session holds the focus': async (_, focus) => {
        focus.elsewhere = true;
      },
    };
    for (const [why, release] of Object.entries(releases)) {
      await stopped(async (driver, focus) => {
        await release(driver, focus);
        const began = Date.now();
        eq((await driver.request('disconnect')).success, true, `${why}: answered`);
        eq(Date.now() - began < FOCUS_DEADLINE_MS, true, `${why}: without waiting`);
        eq((await driver.awaitTerminated()).length, 1, `${why}: the session ended`);
      });
    }
  });
});
