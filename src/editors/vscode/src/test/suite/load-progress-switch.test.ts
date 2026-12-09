// Implements [SE-LOADING-FEEDBACK] and [PERF-PROGRESSIVE-LOAD].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { wireLoadProgressBar } from '../../load-progress.js';
import * as state from '../../state.js';
import { recordProgress } from './progress-kit';
import { pollUntilResult, removeDirRecursive } from './test-helpers';
import { SETTLE_MS } from './test-timeouts';

suite('Solution Explorer progress across live selection changes', () => {
  test('a new active solution gets a fresh native progress bar', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-bar-switch-'));
    const first = path.join(root, 'First.slnx');
    const second = path.join(root, 'Second.slnx');
    for (const solution of [first, second]) fs.writeFileSync(solution, '<Solution />');
    state.clear();
    const native = recordProgress();
    const bar = wireLoadProgressBar(
      state.loadPhase,
      state.loadProgress,
      state.pendingLoadLanguages,
      state.solutionPath,
    );
    try {
      state.prepareSolutionSwitch(first);
      let phase = state.beginLoading(first);
      state.recordLoadProgress({
        solutionPath: first,
        language: 'fsharp',
        phase: 'loaded',
        done: 9,
        total: 10,
        project: path.join(root, 'First.fsproj'),
      });
      assert.equal(native.calls.length, 1);
      assert.equal(native.calls[0]?.settledAt, undefined);

      state.prepareSolutionSwitch(second);
      phase = state.beginLoading(second);
      assert.equal(native.calls.length, 2, 'Second gets an independent progress bar');
      await pollUntilResult(
        () => Promise.resolve(native.calls[0]?.settledAt),
        (settled) => settled !== undefined,
        SETTLE_MS,
      );
      assert.equal(
        native.calls[1]?.settledAt,
        undefined,
        'the previous bar closing leaves the new one open',
      );

      state.recordLoadProgress({
        solutionPath: second,
        language: 'fsharp',
        phase: 'ready',
        done: 0,
        total: 0,
      });
      state.endLoadPhase(phase);
      await pollUntilResult(
        () => Promise.resolve(native.calls[1]?.settledAt),
        (settled) => settled !== undefined,
        SETTLE_MS,
      );
      assert.equal(native.calls.length, 2, 'the terminal event settles the new bar');
    } finally {
      bar.dispose();
      native.restore();
      state.clear();
      removeDirRecursive(root);
    }
  });
});
