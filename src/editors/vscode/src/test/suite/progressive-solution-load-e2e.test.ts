/**
 * Hover loading fallback, synchronous native `withProgress` & determinate
 * `increment: 0` regression, startup `initializationOptions`, and real-host
 * mixed-solution E2E streaming `sharplsp/loadProgress`.
 * Implements [PERF-PROGRESSIVE-LOAD], [SE-LOADING-FEEDBACK], and [HOVER-ERRORS].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { type LanguageClient } from 'vscode-languageclient/node';
import { VIEW_SOLUTION_EXPLORER } from '../../constants.js';
import type { SharpLspExtensionApi } from '../../extension.js';
import {
  loadingHoverMessage,
  type LoadProgressNotification,
  parseLoadProgressNotification,
  projectLoadStateFor,
  summarizeLoadProgress,
  wireLoadProgressBar,
} from '../../load-progress.js';
import {
  buildInitializationOptions,
  soleSolutionInDirectory,
  solutionLoader,
} from '../../solution-load.js';
import * as state from '../../state.js';
import { type ExplorerNode } from '../../tree-nodes.js';
import { recordProgress } from './progress-kit';
import { EXTENSION_ID, pollUntilResult, removeDirRecursive, mustHave } from './test-helpers';
import { LSP_RESPONSE_MS } from './test-timeouts';
import { nodeLabel } from './tree-node-kit';

function iconIdOf(node: ExplorerNode): string {
  return node.iconPath instanceof vscode.ThemeIcon ? node.iconPath.id : '';
}

function progressEvent(
  solutionPath: string,
  language: 'csharp' | 'fsharp',
  phase: 'restoring' | 'loading' | 'loaded' | 'ready' | 'failed',
  project?: string,
  done = 0,
  total = 1,
  message?: string,
): LoadProgressNotification {
  return {
    solutionPath,
    language,
    phase,
    ...(project !== undefined ? { project } : {}),
    done,
    total,
    ...(message !== undefined ? { message } : {}),
  };
}

function waitMs(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function writeRealMixedSolution(liveDir: string): string {
  const liveFsDir = path.join(liveDir, 'LiveFs');
  const liveCsDir = path.join(liveDir, 'LiveCs');
  fs.mkdirSync(liveFsDir, { recursive: true });
  fs.mkdirSync(liveCsDir, { recursive: true });
  const liveSln = path.join(liveDir, 'FreshMixed.slnx');
  fs.writeFileSync(
    path.join(liveFsDir, 'LiveFs.fsproj'),
    '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup><Compile Include="Library.fs" /></ItemGroup></Project>',
  );
  fs.writeFileSync(
    path.join(liveFsDir, 'Library.fs'),
    'namespace LiveFs\nmodule Math =\n  let add a b = a + b\n',
  );
  fs.writeFileSync(
    path.join(liveCsDir, 'LiveCs.csproj'),
    '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>',
  );
  fs.writeFileSync(
    path.join(liveCsDir, 'Greeter.cs'),
    'namespace LiveCs;\npublic sealed class Greeter { public string Hello() => "hi"; }\n',
  );
  fs.writeFileSync(
    liveSln,
    '<Solution>\n  <Project Path="LiveFs/LiveFs.fsproj" />\n  <Project Path="LiveCs/LiveCs.csproj" />\n</Solution>\n',
  );
  return liveSln;
}

suite('Progressive Background Solution Load E2E [PERF-PROGRESSIVE-LOAD] [HOVER-ERRORS]', () => {
  let tmpRoot: string;

  setup(() => {
    tmpRoot = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-proge2e-')));
    state.clear();
  });

  teardown(() => {
    state.clear();
    removeDirRecursive(tmpRoot);
  });

  test('returning to a solution ignores queued ready from its earlier open', async () => {
    const first = writeRealMixedSolution(path.join(tmpRoot, 'First'));
    const second = writeRealMixedSolution(path.join(tmpRoot, 'Second'));
    const requests: { solutionPath: string; loadId?: number }[] = [];
    const client = {
      sendRequest: (method: string, params: { solutionPath: string; loadId?: number }) => {
        assert.equal(method, 'sharplsp/loadSolution');
        requests.push(params);
        return Promise.resolve({ success: true, languages: ['fsharp'] });
      },
    } as unknown as LanguageClient;
    const loader = solutionLoader({ client: () => client, explorer: () => undefined });
    const select = async (target: string): Promise<void> => {
      await loader.load({ path: target, name: 'FreshMixed.slnx' });
    };
    const ready = (loadId: number): void => {
      const event = parseLoadProgressNotification({
        solutionPath: first,
        language: 'fsharp',
        phase: 'ready',
        loadId,
      });
      assert.ok(event);
      state.recordLoadProgress(event);
    };
    await select(first);
    const retired = state.selectionGeneration.peek();
    await select(second);
    await select(first);
    const current = state.selectionGeneration.peek();
    assert.ok(current > retired);
    assert.equal(state.pendingLoadLanguages.peek().has('fsharp'), true);

    ready(retired);
    assert.equal(
      state.pendingLoadLanguages.peek().has('fsharp'),
      true,
      'an old ready must not settle the current open',
    );
    assert.equal(
      loadingHoverMessage(
        state.loadPhase.peek(),
        state.loadProgress.peek(),
        'fsharp',
        state.pendingLoadLanguages.peek(),
      ),
      'Loading solution…',
    );
    ready(current);
    assert.equal(state.pendingLoadLanguages.peek().size, 0);
    assert.equal(state.loadProgress.peek()?.languages.get('fsharp')?.phase, 'ready');
    assert.deepEqual(
      requests.map((request) => request.solutionPath),
      [first, second, first],
    );
    assert.equal(requests[0]?.loadId, retired);
    assert.equal(requests[2]?.loadId, current);
  });

  test('loadingHoverMessage, synchronous withProgress bar shares, and buildInitializationOptions', async function () {
    this.timeout(LSP_RESPONSE_MS);
    const sln = path.join(tmpRoot, 'HoverTest.sln');
    const fsProjPath = path.join(tmpRoot, 'FsApp', 'FsApp.fsproj');

    // Interaction 1: early loadPhase=loading AND post-fetch pendingLoadLanguages (warm-load gap)
    // promptly say "Loading solution…", then per-language loadProgress scopes it per language.
    const earlyPhase = state.beginLoading(sln);
    assert.strictEqual(
      loadingHoverMessage(
        state.loadPhase.peek(),
        state.loadProgress.peek(),
        'fsharp',
        state.pendingLoadLanguages.peek(),
      ),
      'Loading solution…',
      'loadPhase=loading provides immediate hover fallback before first host loadProgress arrives',
    );
    state.endLoadPhase(earlyPhase);

    state.markSidecarLoadPending(['fsharp']);
    assert.strictEqual(
      loadingHoverMessage(
        state.loadPhase.peek(),
        state.loadProgress.peek(),
        'fsharp',
        state.pendingLoadLanguages.peek(),
      ),
      'Loading solution…',
      'pendingLoadLanguages closes the warm-load hover gap after loadPhase returns to idle',
    );
    assert.strictEqual(
      loadingHoverMessage(
        state.loadPhase.peek(),
        state.loadProgress.peek(),
        'csharp',
        state.pendingLoadLanguages.peek(),
      ),
      undefined,
      'non-pending language proceeds directly to semantic hover',
    );

    // Interaction 2: synchronous native window.withProgress stays open until ready, keeps
    // restore <= 40% share, advances load past 40%, and emits increment: 0 when determinate.
    let syncBarSettled = false;
    const syncReports: { message?: string; increment?: number }[] = [];
    const origWithProgress = vscode.window.withProgress;
    (vscode.window as { withProgress: typeof vscode.window.withProgress }).withProgress = <R>(
      _options: vscode.ProgressOptions,
      task: (
        progress: vscode.Progress<{ message?: string; increment?: number }>,
        token: vscode.CancellationToken,
      ) => Thenable<R>,
    ): Thenable<R> => {
      const done = Promise.resolve(
        task(
          {
            report: (value) => {
              syncReports.push(value);
            },
          },
          {
            isCancellationRequested: false,
            onCancellationRequested: () => new vscode.Disposable(() => undefined),
          },
        ),
      );
      void done.finally(() => {
        syncBarSettled = true;
      });
      return done;
    };
    const syncBar = wireLoadProgressBar(
      state.loadPhase,
      state.loadProgress,
      state.pendingLoadLanguages,
      state.solutionPath,
    );
    try {
      state.prepareSolutionSwitch(sln);
      state.recordLoadProgress(progressEvent(sln, 'fsharp', 'restoring', fsProjPath, 2, 2));
      await waitMs(20);
      assert.strictEqual(syncBarSettled, false, 'synchronous withProgress stays open until ready');
      const restoreTotal = syncReports.reduce((sum, r) => sum + (r.increment ?? 0), 0);
      assert.ok(
        restoreTotal <= 40 && restoreTotal > 0,
        `restore share <=40%; got ${String(restoreTotal)}`,
      );
      state.recordLoadProgress(progressEvent(sln, 'fsharp', 'restoring', fsProjPath, 2, 2));
      assert.strictEqual(
        syncReports[syncReports.length - 1]?.increment,
        0,
        'determinate progress bar keeps increment: 0 on message-only updates',
      );
      state.recordLoadProgress(progressEvent(sln, 'fsharp', 'loaded', fsProjPath, 1, 2));
      const loadTotal = syncReports.reduce((sum, r) => sum + (r.increment ?? 0), 0);
      assert.ok(loadTotal > 40 && loadTotal < 100, `load share >40%; got ${String(loadTotal)}`);
      state.recordLoadProgress(progressEvent(sln, 'fsharp', 'ready', undefined, 2, 2));
      await waitMs(20);
      assert.strictEqual(syncBarSettled, true, 'synchronous withProgress settles once idle');
    } finally {
      syncBar.dispose();
      state.clearLoadProgress();
      (vscode.window as { withProgress: typeof vscode.window.withProgress }).withProgress =
        origWithProgress;
    }

    // Interaction 3: per-project loaded holds Loading hover until terminal ready; init options carry solutionPath.
    state.solutionPath.value = sln;
    state.recordLoadProgress(progressEvent(sln, 'fsharp', 'restoring', fsProjPath, 0, 2));
    assert.ok(
      loadingHoverMessage(state.loadPhase.peek(), state.loadProgress.peek(), 'fsharp')?.startsWith(
        'Loading solution…',
      ),
    );
    assert.strictEqual(
      loadingHoverMessage(state.loadPhase.peek(), state.loadProgress.peek(), 'csharp'),
      undefined,
    );
    state.recordLoadProgress(progressEvent(sln, 'fsharp', 'loaded', fsProjPath, 1, 2));
    assert.ok(
      loadingHoverMessage(state.loadPhase.peek(), state.loadProgress.peek(), 'fsharp')?.startsWith(
        'Loading solution…',
      ),
      'Loading hover stays active until language terminal ready frees IPC',
    );
    state.recordLoadProgress(progressEvent(sln, 'fsharp', 'ready', undefined, 2, 2));
    assert.strictEqual(
      loadingHoverMessage(state.loadPhase.peek(), state.loadProgress.peek(), 'fsharp'),
      undefined,
      'terminal ready immediately unlocks full semantic hover',
    );
    // Project-scoped `failed` restore progress (even when done === total) MUST NOT end the
    // language, clear pending hover, close the progress bar, or jump past restore percent.
    state.markSidecarLoadPending(['csharp']);
    const failProj = path.join(tmpRoot, 'BadRestore', 'BadRestore.csproj');
    state.recordLoadProgress(progressEvent(sln, 'csharp', 'restoring', failProj, 0, 1));
    state.recordLoadProgress(
      progressEvent(sln, 'csharp', 'failed', failProj, 1, 1, 'restore timed out'),
    );
    assert.strictEqual(
      state.loadProgress.peek()?.languages.get('csharp')?.active,
      true,
      'project-scoped failed restore keeps language active even when done === total',
    );
    assert.strictEqual(
      state.pendingLoadLanguages.peek().has('csharp'),
      true,
      'project-scoped failed restore keeps pendingLoadLanguages active',
    );
    assert.ok(
      loadingHoverMessage(
        state.loadPhase.peek(),
        state.loadProgress.peek(),
        'csharp',
        state.pendingLoadLanguages.peek(),
      )?.includes('Loading solution…'),
      'project-scoped failed restore keeps loading hover active',
    );
    const restoreFailSummary = summarizeLoadProgress(
      state.loadPhase.peek(),
      state.loadProgress.peek(),
      state.pendingLoadLanguages.peek(),
      sln,
    );
    assert.ok(restoreFailSummary !== undefined, 'progress summary stays active after project fail');
    assert.ok(
      (restoreFailSummary.percent ?? 0) <= 40,
      `restore-band project failure must stay <=40%, got ${String(restoreFailSummary.percent)}`,
    );
    assert.strictEqual(
      projectLoadStateFor(state.loadProgress.peek(), failProj)?.phase,
      'failed',
      'failed project itself records failed phase',
    );
    state.recordLoadProgress(progressEvent(sln, 'csharp', 'ready', undefined, 1, 1));
    assert.strictEqual(state.loadProgress.peek()?.languages.get('csharp')?.active, false);
    assert.strictEqual(state.pendingLoadLanguages.peek().has('csharp'), false);
    assert.strictEqual(
      projectLoadStateFor(state.loadProgress.peek(), failProj)?.phase,
      'failed',
      'terminal ready preserves per-project failed state',
    );
    assert.strictEqual(parseLoadProgressNotification(null), undefined);
    assert.strictEqual(
      parseLoadProgressNotification({ language: 'vb', phase: 'ready' }),
      undefined,
    );
    assert.deepStrictEqual(buildInitializationOptions([], sln), {
      solutionPicker: true,
      solutionPath: sln,
    });
    assert.deepStrictEqual(buildInitializationOptions(['razorx'], undefined), {
      solutionPicker: true,
      sharplsp: { templates: { extensions: ['razorx'] } },
    });
    const soleDir = path.join(tmpRoot, 'sole-root');
    fs.mkdirSync(soleDir, { recursive: true });
    const soleSln = path.join(soleDir, 'Only.sln');
    fs.writeFileSync(soleSln, '');
    assert.strictEqual(soleSolutionInDirectory(soleDir), soleSln);
    fs.writeFileSync(path.join(soleDir, 'Second.slnx'), '<Solution />');
    assert.strictEqual(soleSolutionInDirectory(soleDir), undefined);
  });

  test('real host and sidecars stream sharplsp/loadProgress for a mixed solution, populate tree before ready, and settle spinners and bar', async function () {
    this.timeout(LSP_RESPONSE_MS * 4);
    const ext = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
    assert.ok(ext, 'SharpLsp extension must be installed');
    const api = await ext.activate();
    assert.ok(api.loadProgress, 'extension exposes centralized loadProgress signal seam');
    const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    assert.ok(root, 'fixture workspace folder exists');

    const liveSln = writeRealMixedSolution(path.join(tmpRoot, 'live-mixed'));
    const seenLangs = new Set<string>();
    let treePopulatedAt: number | undefined;
    let bothReadyAt: number | undefined;
    const checkTree = (): void => {
      if (treePopulatedAt !== undefined) return;
      const nodes = (api.explorerProvider.getChildren() as ExplorerNode[] | undefined) ?? [];
      const slnNode = nodes.find(
        (n) => n.contextValue === 'solution' && nodeLabel(n) === 'FreshMixed.slnx',
      );
      const names = (slnNode?.children ?? []).map(nodeLabel);
      if (names.some((n) => n.startsWith('LiveFs')) && names.some((n) => n.startsWith('LiveCs'))) {
        treePopulatedAt = Date.now();
      }
    };
    // The fixture's own startup load must settle first, or its still-open bar hides this one.
    const idle = await pollUntilResult(
      () => Promise.resolve(api.statusBar?.text ?? ''),
      (text) => !text.includes('Loading') && !text.includes('Searching'),
      LSP_RESPONSE_MS * 2,
      undefined,
      'the startup load to settle',
    );
    assert.ok(!idle.includes('Loading'), `startup load settled before the pick: ${idle}`);
    const progress = recordProgress();
    const stopTree = api.explorerProvider.onDidChangeTreeData(() => {
      checkTree();
    });
    const stopProgress = api.loadProgress.subscribe((snapshot) => {
      if (snapshot?.solutionPath.endsWith('FreshMixed.slnx') !== true) return;
      for (const [lang, langState] of snapshot.languages) {
        seenLangs.add(lang);
        if (langState.active) checkTree();
      }
      const fsLang = snapshot.languages.get('fsharp');
      const csLang = snapshot.languages.get('csharp');
      if (bothReadyAt === undefined && fsLang?.active === false && csLang?.active === false) {
        bothReadyAt = Date.now();
      }
    });

    try {
      await vscode.commands.executeCommand('sharplsp.openSolution', liveSln);
      await pollUntilResult(
        async () => {
          checkTree();
          const roots = (api.explorerProvider.getChildren() as ExplorerNode[] | undefined) ?? [];
          const snap = api.loadProgress?.peek();
          return {
            done: bothReadyAt !== undefined && treePopulatedAt !== undefined,
            treePopulatedAt,
            bothReadyAt,
            seenLangs: [...seenLangs],
            rootLabels: roots.map(nodeLabel),
            childLabels: (roots[0]?.children ?? []).map(nodeLabel),
            snapPath: snap?.solutionPath,
            snapLangs: snap
              ? [...snap.languages.entries()].map(([k, v]) => `${k}:${v.phase}:${String(v.active)}`)
              : [],
          };
        },
        (s) => s.done,
        LSP_RESPONSE_MS * 2,
        150,
      );
      await waitMs(80);

      assert.ok(
        seenLangs.has('fsharp') && seenLangs.has('csharp'),
        'real host streamed both F# and C# loadProgress',
      );
      assert.ok(
        treePopulatedAt !== undefined &&
          bothReadyAt !== undefined &&
          treePopulatedAt <= bothReadyAt,
        `tree must populate before/by compiler ready (tree=${String(treePopulatedAt)}, ready=${String(bothReadyAt)})`,
      );
      const liveRoots = (api.explorerProvider.getChildren() as ExplorerNode[] | undefined) ?? [];
      const slnRoot = liveRoots[0];
      assert.strictEqual(nodeLabel(mustHave(slnRoot, 'slnRoot')), 'FreshMixed.slnx');
      assert.strictEqual(slnRoot?.children.length, 2, 'both LiveFs and LiveCs rendered');
      for (const projNode of slnRoot?.children ?? []) {
        assert.strictEqual(iconIdOf(projNode), 'project', `${nodeLabel(projNode)} settled`);
        assert.strictEqual(projNode.description, '', `${nodeLabel(projNode)} cleared description`);
      }
      assert.ok(
        progress.calls.some(
          (c) =>
            typeof c.options.location === 'object' &&
            'viewId' in c.options.location &&
            c.options.location.viewId === VIEW_SOLUTION_EXPLORER,
        ),
        'real load opened Solution Explorer view-title progress bar',
      );
      assert.ok(
        progress.calls.every((c) => c.settledAt !== undefined),
        'real view-title progress bar settled cleanly when both languages reached ready',
      );
      assert.ok(
        api.statusBar?.text.includes('$(flame)') === true,
        `real status bar settled to Running flame; got: ${String(api.statusBar?.text)}`,
      );
    } finally {
      stopProgress();
      stopTree.dispose();
      progress.restore();
      await vscode.commands.executeCommand(
        'sharplsp.openSolution',
        path.join(root, 'TestFixtures.sln'),
      );
    }
  });
});
