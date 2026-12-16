// Implements [SHARPLSP-ARCHITECTURE-STATE]: one root of signals, sharing nothing.
import * as assert from 'node:assert/strict';
import { State, type LanguageClient } from 'vscode-languageclient/node';
import { App } from '../../app.js';
import { effect, Signal } from '../../signals.js';
import {
  ServerState,
  clear,
  cycleSortOrder,
  loadSolution,
  refresh,
  SortOrder,
  type WorkspaceSymbolsResponse,
} from '../../state.js';
import { addNuGetLoading, setNuGetToast } from '../../nuget-browser/store.js';
import { record } from '../../tutorial/progress.js';
import { ALL_STEPS } from '../../tutorial/steps.js';
import { liveApp, testApp } from './app-kit';
import { LSP_RESPONSE_MS } from './test-timeouts';

/** Every field of `app`, by name. */
function fields(app: App): readonly (readonly [string, unknown])[] {
  return Object.entries(app);
}

/** A server that answers each explorer request only when the test says so. */
function heldServer(app: App): ((project: string) => void)[] {
  const replies: ((project: string) => void)[] = [];
  app.client.value = {
    state: State.Running,
    sendRequest: async () =>
      await new Promise<WorkspaceSymbolsResponse>((resolve) => {
        replies.push((name) => {
          const projects = [{ name, path: `/work/${name}.csproj`, symbols: [] }];
          resolve({ projects, solutionFolders: [] });
        });
      }),
  } as unknown as LanguageClient;
  return replies;
}

/** Answer the held request at `index`, then let everything it wakes run. */
async function answer(replies: ((project: string) => void)[], index: number): Promise<void> {
  const reply = replies[index];
  assert.ok(reply, `request ${String(index)} was sent`);
  reply(`Reply${String(index)}`);
  await new Promise((resolve) => setImmediate(resolve));
}

suite('The root of extension state', () => {
  const app = testApp();

  test('holds nothing but signals, and two roots share none of them', () => {
    const other = new App();
    const names = fields(app).map(([name]) => name);
    assert.ok(names.length > 80, `the root holds the extension's state: ${String(names.length)}`);
    assert.deepStrictEqual(
      fields(other).map(([name]) => name),
      names,
    );
    const others = new Map(fields(other));
    for (const [name, held] of fields(app)) {
      const twin = others.get(name);
      assert.ok(held instanceof Signal && twin instanceof Signal, `${name} is a signal`);
      assert.notStrictEqual(held, twin, `${name} belongs to one root`);
      const value: unknown = held.peek();
      if (typeof value === 'object' && value !== null && name !== 'tutorialProgress') {
        assert.notStrictEqual(value, twin.peek(), `${name} starts from its own value`);
      }
    }
  });

  test('a change reaches its own root and no other', () => {
    const [first, second] = [new App(), new App()];
    const step = ALL_STEPS[0];
    assert.ok(step, 'the tutorial has steps');
    cycleSortOrder(first);
    addNuGetLoading(first, 'targets');
    setNuGetToast(first, { kind: 'success', text: 'Installed' });
    record(first, step);
    first.serverState.value = ServerState.Running;
    first.pendingDirtyProjects.peek().add('/a.fsproj');

    assert.strictEqual(first.sortOrder.peek(), SortOrder.Accessibility);
    assert.strictEqual(second.sortOrder.peek(), SortOrder.Alphabetical);
    assert.deepStrictEqual([...first.nugetLoading.peek()], ['targets']);
    assert.strictEqual(second.nugetLoading.peek().size, 0);
    assert.strictEqual(second.nugetToast.peek(), undefined);
    assert.strictEqual(first.tutorialProgress.peek().done.length, 1);
    assert.strictEqual(second.tutorialProgress.peek().done.length, 0);
    assert.strictEqual(second.serverState.peek(), ServerState.Starting);
    assert.strictEqual(second.pendingDirtyProjects.peek().size, 0);

    clear(first);
    assert.strictEqual(first.pendingDirtyProjects.peek().size, 0, 'clearing empties the root');
    assert.strictEqual(first.sortOrder.peek(), SortOrder.Accessibility, 'and keeps preferences');
  });

  test('signals report changes only, and announce mutations in place', () => {
    const rows = new Signal<Set<string>>(new Set());
    const reported: number[] = [];
    const rendered: number[] = [];
    const stopReports = rows.subscribe((value) => reported.push(value.size));
    const stopRender = effect(() => {
      rendered.push(rows.value.size);
    });
    assert.deepStrictEqual([reported, rendered], [[], [0]], 'a subscriber is not told the present');

    rows.peek().add('a');
    assert.deepStrictEqual([reported, rendered], [[], [0]], 'an unannounced mutation is silent');
    rows.notify();
    assert.deepStrictEqual([reported, rendered], [[1], [0, 1]]);
    rows.value = new Set(['a', 'b', 'c']);
    assert.deepStrictEqual(
      [reported, rendered],
      [
        [1, 3],
        [0, 1, 3],
      ],
    );

    stopReports();
    stopRender();
    rows.value = new Set();
    rows.notify();
    assert.deepStrictEqual([reported.length, rendered.length], [2, 3], 'disposed readers are done');
  });

  // [SE-LOADING-FEEDBACK]: a load is over when the explorer has its projects.
  test('a load overtaken by refreshes ends with the newest answer, not before it', async () => {
    const replies = heldServer(app);
    let ended = false;
    const load = loadSolution(app, '/work/All.slnx').then(() => {
      ended = true;
    });
    const refreshes = [refresh(app), refresh(app)];
    assert.strictEqual(replies.length, 3, 'each refresh asks again');

    await answer(replies, 0);
    assert.strictEqual(ended, false, 'the overtaken answer does not end the load');
    assert.strictEqual(app.symbolsState.peek().kind, 'empty', 'and is not shown');
    assert.strictEqual(app.loadPhase.peek().kind, 'loading', 'so progress stays visible');
    await answer(replies, 1);
    assert.strictEqual(ended, false, 'nor does the second');
    await answer(replies, 2);
    await Promise.all([load, ...refreshes]);
    const shown = app.symbolsState.peek();
    assert.ok(shown.kind === 'loaded', 'the projects are there when the load ends');
    assert.deepStrictEqual(
      shown.response.projects.map(({ name }) => name),
      ['Reply2'],
    );
    assert.strictEqual(app.loadPhase.peek().kind, 'idle');

    const closed = loadSolution(app, '/work/Other.slnx');
    clear(app);
    await answer(replies, 3);
    await closed;
    assert.strictEqual(app.symbolsState.peek().kind, 'empty', 'a closed solution stays closed');
    assert.strictEqual(app.loadPhase.peek().kind, 'idle', 'and leaves no progress behind');
  });

  test('the running extension answers from a root of its own', async function () {
    this.timeout(LSP_RESPONSE_MS);
    const live = await liveApp();
    assert.notStrictEqual(live, app);
    assert.deepStrictEqual(Object.keys(live), Object.keys(app), 'the same root ships');
    assert.ok(live.statusBar.peek(), 'activation published the status bar');
    assert.ok(live.explorerProvider.peek(), 'and the Solution Explorer');
    assert.strictEqual(app.statusBar.peek(), undefined, 'and nothing reached this root');
  });
});
