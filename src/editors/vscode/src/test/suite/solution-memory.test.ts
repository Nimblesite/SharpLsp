/**
 * The solution a user picks is remembered per workspace, so reloading the window
 * reopens it instead of asking again. A repo holding many solutions (fixtures,
 * samples, the real one) otherwise re-prompts on every reload, and one wrong
 * pick silently empties the Solution Explorer and the Test Explorer.
 * Implements [SE-SOLUTION].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import type { LanguageClient } from 'vscode-languageclient/node';
import { findSolutions, type SolutionSelection } from '../../solution.js';
import { clearLoadProgress } from '../../state.js';
import { activation, WorkspaceMemory } from './solution-loader-kit';
import { installUiStubs, type UiStubs } from './ui-stubs';
import { testApp } from './app-kit.js';

/** The pick a user would make that is NOT the first offered. */
function notFirst(offered: readonly SolutionSelection[]): SolutionSelection {
  const picked = offered.at(-1);
  assert.ok(picked !== undefined && offered.length >= 2, 'the premise: several solutions');
  return picked;
}

suite('Solution memory across window reloads [SE-SOLUTION]', () => {
  const app = testApp();
  let stubs: UiStubs;
  setup(() => {
    stubs = installUiStubs();
  });
  teardown(() => {
    stubs.restore();
  });

  test('a reload reopens the solution the user picked instead of asking again', async () => {
    const memory = new WorkspaceMemory();
    const offered = await findSolutions();
    const picked = notFirst(offered);

    // 1 — first open: several solutions, so the user is asked and picks one.
    const firstLoads: string[] = [];
    stubs.queuePick((items) => items.find((item) => labelOf(item) === picked.name));
    await activation(app, memory, firstLoads).selectAndLoad();
    assert.strictEqual(stubs.log.quickPickItems.length, 1, 'the first open asks once');
    assert.deepStrictEqual(firstLoads, [picked.path], 'the picked solution is the one loaded');
    assert.ok(fs.existsSync(picked.path), 'the picked solution is a real file');

    // 2 — the window reloads: a NEW activation over the SAME workspace storage.
    const reloadLoads: string[] = [];
    await activation(app, memory, reloadLoads).selectAndLoad();
    assert.strictEqual(stubs.log.quickPickItems.length, 1, 'a reload never asks again');
    assert.deepStrictEqual(reloadLoads, [picked.path], 'the reload reopens the same solution');
    assert.strictEqual(path.basename(reloadLoads[0] ?? ''), picked.name, 'by its own file');
  });

  for (const rejected of [false, true])
    test(`a late compiler ${rejected ? 'failure' : 'acknowledgement'} cannot restore the previous solution choice`, async () => {
      const offered = await findSolutions();
      const earlier = offered[0];
      assert.ok(earlier !== undefined, 'the first solution exists');
      const latest = notFirst(offered);
      const memory = new WorkspaceMemory();
      const loaded: string[] = [];
      const requested: string[] = [];
      let releaseEarlier: (() => void) | undefined;
      const client = {
        sendRequest: async (method: string, params: { readonly solutionPath: string }) => {
          assert.strictEqual(method, 'sharplsp/loadSolution');
          requested.push(params.solutionPath);
          if (params.solutionPath === earlier.path) {
            await new Promise<void>((resolve, reject) => {
              releaseEarlier = rejected
                ? () => {
                    reject(new Error('Earlier request rejected'));
                  }
                : resolve;
            });
          }
          return { success: true };
        },
      } as unknown as LanguageClient;

      const previous = app.solutionPath.peek();
      try {
        const loader = activation(app, memory, loaded, client);
        const first = loader.load(earlier);
        await loader.load(latest);
        assert.deepStrictEqual(requested, [earlier.path, latest.path]);
        assert.deepStrictEqual(
          loaded,
          [latest.path],
          'the latest pick is visible while the first waits',
        );
        const latestPending = app.pendingLoadLanguages.peek();
        assert.ok(latestPending.size > 0, 'the latest solution is still loading');

        assert.ok(releaseEarlier !== undefined, 'the earlier request is still in flight');
        releaseEarlier();
        await first;
        assert.deepStrictEqual(
          loaded,
          [latest.path],
          'a late acknowledgement cannot reload the tree',
        );
        assert.strictEqual(
          app.solutionPath.peek(),
          latest.path,
          'the active solution stays selected',
        );
        assert.deepStrictEqual(
          app.pendingLoadLanguages.peek(),
          latestPending,
          'the latest load stays pending',
        );

        const reopened: string[] = [];
        await activation(app, memory, reopened).selectAndLoad();
        assert.deepStrictEqual(reopened, [latest.path], 'the next window reopens the latest pick');
      } finally {
        releaseEarlier?.();
        clearLoadProgress(app);
        app.solutionPath.value = previous;
      }
    });
});

/** The label of a QuickPick item the solution picker offers. */
function labelOf(item: unknown): string | undefined {
  return (item as { readonly label?: string }).label;
}
