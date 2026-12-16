// Implements [SHARPLSP-ARCHITECTURE-STATE]: one root of signals, sharing nothing.
import * as assert from 'node:assert/strict';
import { App } from '../../app.js';
import { effect, Signal } from '../../signals.js';
import { ServerState, clear, cycleSortOrder, SortOrder } from '../../state.js';
import { addNuGetLoading, setNuGetToast } from '../../nuget-browser/store.js';
import { record } from '../../tutorial/progress.js';
import { ALL_STEPS } from '../../tutorial/steps.js';
import { liveApp, testApp } from './app-kit';
import { LSP_RESPONSE_MS } from './test-timeouts';

/** Every field of `app`, by name. */
function fields(app: App): readonly (readonly [string, unknown])[] {
  return Object.entries(app);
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
