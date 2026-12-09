// Implements [SE-LOADING-FEEDBACK] and [PERF-PROGRESSIVE-LOAD].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import { ProgressLocation, window } from 'vscode';
import { wireLoadProgressBar } from '../../load-progress.js';
import { joinPath } from '../../paths.js';
import * as state from '../../state.js';
import { recordProgress } from './progress-kit';
import { pollUntilResult, removeDirRecursive } from './test-helpers';
import { SETTLE_MS } from './test-timeouts';

suite('Solution Explorer progress across live selection changes', () => {
  test('a new active solution gets a fresh native progress bar', async () => {
    const root = fs.mkdtempSync(joinPath(os.tmpdir(), 'slsp-bar-switch-'));
    const first = joinPath(root, 'ProgressSwitchFirst.slnx');
    const second = joinPath(root, 'ProgressSwitchSecond.slnx');
    for (const solution of [first, second]) fs.writeFileSync(solution, '<Solution />');
    state.clear();
    const native = recordProgress();
    const solutionBars = (name: string) =>
      native.calls.filter((call) =>
        call.reports.some((report) => report.message === `Loading ${name}…`),
      );
    const bar = wireLoadProgressBar(
      state.loadPhase,
      state.loadProgress,
      state.pendingLoadLanguages,
      state.solutionPath,
    );
    try {
      state.prepareSolutionSwitch(first);
      state.beginLoading(first);
      const firstBar = await pollUntilResult(
        () => Promise.resolve(solutionBars('ProgressSwitchFirst.slnx')[0]),
        (call) => call !== undefined,
        SETTLE_MS,
      );
      assert.ok(firstBar);
      state.recordLoadProgress({
        solutionPath: first,
        language: 'fsharp',
        phase: 'loaded',
        done: 9,
        total: 10,
        project: joinPath(root, 'First.fsproj'),
      });
      assert.equal(firstBar.settledAt, undefined);
      assert.ok(
        firstBar.reports.some(
          (report) =>
            report.message?.startsWith('Loading 9/10 projects') && (report.increment ?? 0) > 0,
        ),
      );

      state.prepareSolutionSwitch(second);
      const phase = state.beginLoading(second);
      const secondBar = await pollUntilResult(
        () => Promise.resolve(solutionBars('ProgressSwitchSecond.slnx')[0]),
        (call) => call !== undefined,
        SETTLE_MS,
      );
      assert.ok(secondBar);
      assert.notEqual(firstBar, secondBar, 'Second gets an independent progress bar');
      assert.equal(secondBar.reports[0]?.increment, undefined, 'Second starts indeterminate');
      await pollUntilResult(
        () => Promise.resolve(firstBar.settledAt),
        (settled) => settled !== undefined,
        SETTLE_MS,
      );
      assert.equal(
        secondBar.settledAt,
        undefined,
        'the previous bar closing leaves the new one open',
      );
      // Workbench progress from another operation can arrive while this load is active.
      await window.withProgress({ location: ProgressLocation.Window }, async (progress) => {
        progress.report({ message: 'Checking packages…' });
      });

      state.recordLoadProgress({
        solutionPath: second,
        language: 'fsharp',
        phase: 'ready',
        done: 0,
        total: 0,
      });
      state.endLoadPhase(phase);
      await pollUntilResult(
        () => Promise.resolve(secondBar.settledAt),
        (settled) => settled !== undefined,
        SETTLE_MS,
      );
      assert.equal(solutionBars('ProgressSwitchFirst.slnx').length, 1);
      assert.equal(solutionBars('ProgressSwitchSecond.slnx').length, 1);
    } finally {
      bar.dispose();
      native.restore();
      state.clear();
      removeDirRecursive(root);
    }
  });
});
