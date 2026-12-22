// One signal per kind of repaint: a rebuilt tree is never lost behind a row's (#743).
// Implements [VSCODE-REACTIVITY-STATE] and [PERF-PROGRESSIVE-LOAD].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { normalizePath } from '../../paths.js';
import * as state from '../../state.js';
import { SolutionExplorerProvider } from '../../tree.js';
import { type ExplorerNode } from '../../tree-nodes.js';
import { removeDirRecursive } from './test-helpers';
import { COMMAND_MS } from './test-timeouts';
import { testApp } from './app-kit.js';
import { makeProject, progressEvent, projectSymbolNode } from './progressive-explorer-kit.js';

suite('Explorer repaint (#743)', () => {
  const app = testApp();
  let tmpRoot = '';

  setup(() => {
    tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-repaint-'));
    state.clear(app);
  });

  teardown(() => {
    state.clear(app);
    removeDirRecursive(tmpRoot);
  });

  for (const extension of ['.fsproj', '.csproj'] as const) {
    test(`a tree rebuilt after ${extension} symbols loaded always repaints whole (#743)`, function () {
      this.timeout(COMMAND_MS);
      const { project, sourcePath } = makeProject(tmpRoot, 'Shown', extension);
      const key = normalizePath(project.path);
      const provider = new SolutionExplorerProvider(app);
      const fired: (ExplorerNode | undefined)[] = [];
      const sub = provider.onDidChangeTreeData((node) => fired.push(node));
      const take = (): (ExplorerNode | undefined)[] => fired.splice(0);
      const shown = (): ExplorerNode | undefined => app.explorerTree.peek().projectNodes.get(key);
      const list = (): void => {
        app.symbolsState.value = { kind: 'loaded', response: { projects: [project] } };
      };
      try {
        app.solutionPath.value = path.join(tmpRoot, 'Repaint.slnx');
        list();
        const first = shown();
        assert.deepEqual(take(), [undefined, undefined], 'the path and the list each repaint');

        const { symbols } = projectSymbolNode(project, sourcePath, 'Loaded');
        app.projectSymbols.peek().set(key, { kind: 'loaded', symbols });
        app.projectSymbolsView.value = { projectKeys: [key] };
        assert.deepEqual(take(), [first], 'arriving symbols repaint their own row');

        for (let refresh = 1; refresh <= 3; refresh += 1) {
          const before = shown();
          list();
          assert.notEqual(shown(), before, 'the refresh replaced the row');
          assert.deepEqual(
            take(),
            [undefined],
            `refresh ${String(refresh)} repaints the tree once`,
          );

          state.recordLoadProgress(
            app,
            progressEvent(app.solutionPath.peek() ?? '', 'csharp', 'restoring', project.path),
          );
          state.recordLoadProgress(
            app,
            progressEvent(app.solutionPath.peek() ?? '', 'csharp', 'ready'),
          );
          assert.ok(
            take().every((node) => node === shown()),
            'progress repaints the shown row',
          );
          assert.equal(shown()?.description, '', 'the row settles');
        }
      } finally {
        sub.dispose();
        provider.dispose();
      }
    });
  }
});
