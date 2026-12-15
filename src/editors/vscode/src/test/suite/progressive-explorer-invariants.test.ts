// Test-first regressions for pi13 #1 (O(Delta P) incremental progressive tree),
// #3 (O(1) URI reveal index + skip icon-only reveal scans), #4 (O(1) in-place
// lazy cache updates), #5 (edit during loading supersedes stale reply),
// #8 (terminal fetch failure settles pending languages), and #9 (removed
// projects pruned from loadProgress).
// Implements [PERF-PROGRESSIVE-LOAD], [SE-LOADING-FEEDBACK], [SE-ACTIVE-EDITOR-SYNC],
// and [VSCODE-REACTIVITY-STATE].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { State, type LanguageClient } from 'vscode-languageclient/node';
import {
  loadingHoverMessage,
  parseLoadProgressNotification,
  summarizeLoadProgress,
  wireLoadProgressBar,
} from '../../load-progress.js';
import { normalizePath } from '../../paths.js';
import * as state from '../../state.js';
import { solutionLoader } from '../../solution-load.js';
import { SolutionExplorerProvider } from '../../tree.js';
import { type ExplorerNode } from '../../tree-nodes.js';
import { removeDirRecursive, mustHave } from './test-helpers';
import { COMMAND_MS } from './test-timeouts';
import { testApp } from './app-kit.js';

function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeRange(line: number): state.LspRange {
  return { start: { line, character: 0 }, end: { line: line + 1, character: 1 } };
}

function makeProject(
  root: string,
  name: string,
  ext: '.fsproj' | '.csproj',
): { readonly project: state.ProjectNode; readonly sourcePath: string } {
  const dir = path.join(root, name);
  fs.mkdirSync(dir, { recursive: true });
  const projPath = path.join(dir, `${name}${ext}`);
  const srcName = ext === '.fsproj' ? 'Lib.fs' : 'Lib.cs';
  const sourcePath = path.join(dir, srcName);
  fs.writeFileSync(projPath, '<Project Sdk="Microsoft.NET.Sdk"></Project>\n');
  fs.writeFileSync(sourcePath, ext === '.fsproj' ? `module ${name}\n` : `namespace ${name};\n`);
  return { project: { name, path: projPath, symbols: [] }, sourcePath };
}

function projectSymbolNode(
  proj: state.ProjectNode,
  sourcePath: string,
  symbolName: string,
): state.ProjectNode {
  return {
    name: proj.name,
    path: proj.path,
    symbols: [
      {
        file: sourcePath,
        symbols: [
          {
            name: symbolName,
            kind: 'Module',
            detail: null,
            access: 'public',
            range: makeRange(0),
            selectionRange: makeRange(0),
            children: [],
          },
        ],
      },
    ],
  };
}

function progressEvent(
  solutionPath: string,
  language: 'fsharp' | 'csharp',
  phase: 'restoring' | 'loading' | 'loaded' | 'ready' | 'failed',
  project?: string,
  done = 1,
  total = 1,
): state.LoadProgressNotification {
  const parsed = parseLoadProgressNotification({
    solutionPath,
    language,
    phase,
    project,
    done,
    total,
  });
  assert.ok(parsed);
  return parsed;
}

async function waitMs(ms: number): Promise<void> {
  await new Promise<void>((resolve) => {
    setTimeout(resolve, ms);
  });
}

suite('Progressive Explorer Invariants (pi13 #1, #3, #4, #5, #8, #9)', () => {
  const app = testApp();
  let tmpRoot = '';

  setup(() => {
    tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-pi13-'));
    state.clear(app);
  });

  teardown(() => {
    state.clear(app);
    app.client.value = undefined;
    removeDirRecursive(tmpRoot);
  });

  test('#1: progressive project batches append incrementally without recreating existing project nodes', async function () {
    this.timeout(COMMAND_MS);
    const sln = path.join(tmpRoot, 'Incremental.slnx');
    const p1 = makeProject(tmpRoot, 'FsFirst', '.fsproj').project;
    const p2 = makeProject(tmpRoot, 'CsSecond', '.csproj').project;
    const p3 = makeProject(tmpRoot, 'FsThird', '.fsproj').project;

    const provider = new SolutionExplorerProvider(app);
    let fullRebuilds = 0;
    const sub = provider.onDidChangeTreeData((node) => {
      if (node === undefined) fullRebuilds += 1;
    });

    try {
      state.prepareSolutionSwitch(app, sln);
      state.recordLoadProgress(app, progressEvent(sln, 'fsharp', 'restoring', p1.path, 1, 3));
      const roots1 = (provider.getChildren() as ExplorerNode[]) ?? [];
      assert.strictEqual(roots1.length, 1);
      const solutionRoot1 = mustHave(roots1[0], 'roots1[0]');
      const node1 = mustHave(solutionRoot1.children[0], 'solutionRoot1.children[0]');
      assert.strictEqual(node1.projectFilePath, p1.path);

      // Batch 2 and Batch 3 arrive before workspaceSymbols: MUST reuse root & node1!
      fullRebuilds = 0;
      state.recordLoadProgress(app, progressEvent(sln, 'csharp', 'restoring', p2.path, 2, 3));
      await waitMs(60);
      state.recordLoadProgress(app, progressEvent(sln, 'fsharp', 'loading', p3.path, 3, 3));
      await waitMs(60);

      const rootsAfter = (provider.getChildren() as ExplorerNode[]) ?? [];
      assert.strictEqual(fullRebuilds, 0, 'progressive additions must NOT trigger full rebuilds');
      assert.strictEqual(rootsAfter[0], solutionRoot1, 'solution root identity preserved');
      assert.strictEqual(rootsAfter[0]?.children.length, 3, 'all 3 projects appended');
      assert.strictEqual(
        rootsAfter[0]?.children[0],
        node1,
        'existing project node identity preserved across progressive batches',
      );
    } finally {
      sub.dispose();
      provider.dispose();
    }
  });

  test('#4 + #5: lazy projectSymbols updates cache in-place (O(1)) and edits during loading supersede stale replies', async function () {
    this.timeout(COMMAND_MS);
    const sln = path.join(tmpRoot, 'LazyEditRace.slnx');
    const fs1 = makeProject(tmpRoot, 'FsEditRace', '.fsproj');
    const cs2 = makeProject(tmpRoot, 'CsSibling', '.csproj');
    const reply1 = deferred<state.ProjectNode>();
    const reply2 = deferred<state.ProjectNode>();
    let fsCalls = 0;

    const fakeClient = {
      state: State.Running,
      sendRequest: async (method: string, params: Record<string, unknown>) => {
        if (method === 'sharplsp/workspaceSymbols') {
          return { projects: [fs1.project, cs2.project], solutionFolders: [] };
        }
        if (method === 'sharplsp/projectSymbols') {
          const project = String(params['project']);
          if (project === fs1.project.path) {
            fsCalls += 1;
            return fsCalls === 1 ? await reply1.promise : await reply2.promise;
          }
          return projectSymbolNode(cs2.project, cs2.sourcePath, 'CsV1');
        }
        throw new Error(`Unexpected method ${method}`);
      },
    } as unknown as LanguageClient;

    const provider = new SolutionExplorerProvider(app);
    const stopRefresh = app.refreshRevision.subscribe(() => {
      void state.refreshPendingChanges(app);
    });
    try {
      app.client.value = fakeClient;
      await provider.loadSolution(sln);
      const initialMapRef = app.projectSymbols.peek();

      // Expand CsSibling -> in-place update keeps the SAME Map reference (no O(P^2) clone!).
      await state.loadProjectSymbols(app, cs2.project.path);
      assert.strictEqual(
        app.projectSymbols.peek(),
        initialMapRef,
        'O(1) in-place projectSymbols update must not clone the cache Map',
      );
      assert.strictEqual(
        app.projectSymbols.peek().get(normalizePath(cs2.project.path))?.kind,
        'loaded',
      );

      // Start loading FsEditRace (token 1 in-flight), then edit its file BEFORE reply 1 lands.
      const firstLoad = state.loadProjectSymbols(app, fs1.project.path);
      assert.strictEqual(
        app.projectSymbols.peek().get(normalizePath(fs1.project.path))?.kind,
        'loading',
      );
      state.scheduleDocumentRefresh(app, fs1.sourcePath, 10);
      await waitMs(40);
      assert.strictEqual(fsCalls, 2, 'edit while loading issued a superseding projectSymbols call');

      // Stale reply 1 (pre-edit) resolves FIRST, then fresh reply 2 (post-edit) resolves.
      reply1.resolve(projectSymbolNode(fs1.project, fs1.sourcePath, 'StalePreEdit'));
      await firstLoad;
      assert.strictEqual(
        app.projectSymbols.peek().get(normalizePath(fs1.project.path))?.kind,
        'loading',
        'stale pre-edit reply must be discarded while newer post-edit request is in flight',
      );

      reply2.resolve(projectSymbolNode(fs1.project, fs1.sourcePath, 'FreshPostEdit'));
      await waitMs(20);
      const finalEntry = app.projectSymbols.peek().get(normalizePath(fs1.project.path));
      assert.strictEqual(finalEntry?.kind, 'loaded');
      if (finalEntry?.kind === 'loaded') {
        assert.strictEqual(finalEntry.symbols[0]?.symbols[0]?.name, 'FreshPostEdit');
      }
    } finally {
      stopRefresh();
      provider.dispose();
    }
  });

  test('#8 + #9: terminal workspaceSymbols failure settles pending languages/hover and refresh prunes removed progress projects', async function () {
    this.timeout(COMMAND_MS);
    const sln = path.join(tmpRoot, 'SettlePrune.slnx');
    const kept = makeProject(tmpRoot, 'FsKept', '.fsproj').project;
    const removed = makeProject(tmpRoot, 'CsRemoved', '.csproj').project;

    // Part A (#8): terminal failure with no host ready settles pendingLoadLanguages + hover + bar.
    const failingClient = {
      state: State.Running,
      sendRequest: async () => {
        throw new Error('Fatal parse error');
      },
    } as unknown as LanguageClient;

    const bar = wireLoadProgressBar(
      app,
      app.loadPhase,
      app.loadProgress,
      app.pendingLoadLanguages,
      app.solutionPath,
    );
    try {
      app.client.value = failingClient;
      state.prepareSolutionSwitch(app, sln);
      state.markSidecarLoadPending(app);
      await state.loadSolution(app, sln);

      assert.strictEqual(
        app.pendingLoadLanguages.peek().size,
        0,
        'terminal workspaceSymbols failure settles pendingLoadLanguages when no progress is active',
      );
      assert.strictEqual(
        summarizeLoadProgress(
          app.loadPhase.peek(),
          app.loadProgress.peek(),
          app.pendingLoadLanguages.peek(),
          app.solutionPath.peek(),
        ),
        undefined,
        'progress summary settles cleanly after terminal fetch failure',
      );
      assert.strictEqual(
        loadingHoverMessage(
          app.loadPhase.peek(),
          app.loadProgress.peek(),
          'fsharp',
          app.pendingLoadLanguages.peek(),
        ),
        undefined,
        'loading hover no longer suppresses F# hover after terminal fetch failure',
      );

      // Part B (#9): removed project is pruned from loadProgress.projects on workspace refresh.
      state.recordLoadProgress(app, progressEvent(sln, 'fsharp', 'loaded', kept.path, 1, 2));
      state.recordLoadProgress(app, progressEvent(sln, 'csharp', 'loaded', removed.path, 2, 2));
      assert.strictEqual(app.loadProgress.peek()?.projects.size, 2);

      app.client.value = {
        state: State.Running,
        sendRequest: async () => ({ projects: [kept], solutionFolders: [] }),
      } as unknown as LanguageClient;
      await state.refresh(app);

      assert.strictEqual(
        app.loadProgress.peek()?.projects.has(normalizePath(kept.path)),
        true,
        'still-present project stays in loadProgress.projects',
      );
      assert.strictEqual(
        app.loadProgress.peek()?.projects.has(normalizePath(removed.path)),
        false,
        'removed project is pruned from loadProgress.projects',
      );
    } finally {
      bar.dispose();
    }
  });

  test('#3: icon-only progress updates do not re-trigger auto-reveal scans', async function () {
    this.timeout(COMMAND_MS);
    const sln = path.join(tmpRoot, 'RevealQuiet.slnx');
    const fs1 = makeProject(tmpRoot, 'FsReveal', '.fsproj');
    const cs2 = makeProject(tmpRoot, 'CsIconOnly', '.csproj');

    app.client.value = {
      state: State.Running,
      sendRequest: async (method: string, params: Record<string, unknown>) => {
        if (method === 'sharplsp/workspaceSymbols') {
          return { projects: [fs1.project, cs2.project], solutionFolders: [] };
        }
        if (method === 'sharplsp/projectSymbols' && params['project'] === fs1.project.path) {
          return projectSymbolNode(fs1.project, fs1.sourcePath, 'FsRevealMod');
        }
        return { name: cs2.project.name, path: cs2.project.path, symbols: [] };
      },
    } as unknown as LanguageClient;

    const provider = new SolutionExplorerProvider(app);
    let revealCalls = 0;
    const fakeTreeView = {
      visible: true,
      onDidChangeVisibility: () => new vscode.Disposable(() => undefined),
      reveal: async () => {
        revealCalls += 1;
      },
    } as unknown as vscode.TreeView<ExplorerNode>;
    const disposables: vscode.Disposable[] = [];
    const fakeContext = { subscriptions: disposables } as unknown as vscode.ExtensionContext;

    try {
      const doc = await vscode.workspace.openTextDocument(fs1.sourcePath);
      await vscode.window.showTextDocument(doc);
      const { wireActiveEditorReveal } = await import('../../explorer-state.js');
      wireActiveEditorReveal(app, fakeContext, fakeTreeView);
      await provider.loadSolution(sln);
      await waitMs(40);
      const afterInitialReveal = revealCalls;
      assert.ok(afterInitialReveal >= 1, 'initial reveal ran once symbols loaded');

      // Burst 10 icon-only progress ticks on CsIconOnly: MUST NOT trigger reveal again!
      for (let i = 0; i < 10; i += 1) {
        state.recordLoadProgress(
          app,
          progressEvent(
            sln,
            'csharp',
            i % 2 === 0 ? 'restoring' : 'loading',
            cs2.project.path,
            1,
            1,
          ),
        );
      }
      await waitMs(60);
      assert.strictEqual(
        revealCalls,
        afterInitialReveal,
        'icon-only progress updates must not re-run auto-reveal',
      );
    } finally {
      for (const d of disposables) d.dispose();
      provider.dispose();
    }
  });

  test('reconciles pendingLoadLanguages with sharplsp/loadSolution languages when a sidecar is disabled', async function () {
    this.timeout(COMMAND_MS);
    const slnA = path.join(tmpRoot, 'DisabledFs.slnx');
    const slnB = path.join(tmpRoot, 'EarlyReady.slnx');
    const slnC = path.join(tmpRoot, 'NoSidecars.slnx');
    const fsProj = makeProject(tmpRoot, 'FsOff', '.fsproj');
    const csProj = makeProject(tmpRoot, 'CsOn', '.csproj');
    const provider = new SolutionExplorerProvider(app);
    const summary = (): ReturnType<typeof summarizeLoadProgress> =>
      summarizeLoadProgress(
        app.loadPhase.peek(),
        app.loadProgress.peek(),
        app.pendingLoadLanguages.peek(),
      );

    try {
      let replyLanguages: readonly string[] = ['csharp'];
      let pendingReply: ReturnType<typeof deferred<unknown>> | undefined;
      const sentLoadIds: number[] = [];
      const fakeClient = {
        state: State.Running,
        sendRequest: async (method: string, params?: { readonly loadId?: number }) => {
          if (method === 'sharplsp/loadSolution') {
            if (params?.loadId !== undefined) sentLoadIds.push(params.loadId);
            return pendingReply !== undefined
              ? await pendingReply.promise
              : { success: true, languages: replyLanguages };
          }
          if (method === 'sharplsp/workspaceSymbols') {
            return { projects: [fsProj.project, csProj.project], solutionFolders: [] };
          }
          return undefined;
        },
      } as unknown as LanguageClient;
      app.client.value = fakeClient;
      const loader = solutionLoader(app, { client: () => fakeClient, explorer: () => provider });

      // Interaction 1: F# sidecar disabled in server; mixed solution has both .fsproj and .csproj.
      await loader.load({ path: slnA, name: 'DisabledFs.slnx' });
      state.recordLoadProgress(
        app,
        progressEvent(slnA, 'csharp', 'restoring', csProj.project.path, 0, 1),
      );
      state.recordLoadProgress(app, progressEvent(slnA, 'csharp', 'ready', undefined, 1, 1));
      assert.deepStrictEqual([...app.pendingLoadLanguages.peek()], []);
      assert.strictEqual(summary(), undefined, 'progress settles once started sidecars are ready');
      assert.strictEqual(
        loadingHoverMessage(
          app.loadPhase.peek(),
          app.loadProgress.peek(),
          'fsharp',
          app.pendingLoadLanguages.peek(),
        ),
        undefined,
        'disabled language files must not be permanently stuck on Loading solution hover',
      );

      // Interaction 2: csharp emits ready BEFORE sharplsp/loadSolution replies (order-independence).
      pendingReply = deferred<unknown>();
      const loadB = loader.load({ path: slnB, name: 'EarlyReady.slnx' });
      state.recordLoadProgress(app, progressEvent(slnB, 'csharp', 'ready', undefined, 1, 1));
      pendingReply.resolve({ success: true, languages: ['csharp'] });
      pendingReply = undefined;
      await loadB;
      assert.deepStrictEqual([...app.pendingLoadLanguages.peek()], []);
      assert.strictEqual(summary(), undefined, 'progress is idle when ready arrived before reply');

      // Interaction 3: server starts zero sidecars -> settles immediately with zero notifications.
      replyLanguages = [];
      await loader.load({ path: slnC, name: 'NoSidecars.slnx' });
      assert.deepStrictEqual([...app.pendingLoadLanguages.peek()], []);
      assert.strictEqual(summary(), undefined, 'progress settles when server starts no sidecars');

      // Interaction 4: dismissing pickAndLoad() mid-load bumps selectionGeneration without
      // dropping active loadId events; a real switch to slnB still rejects stale loadIdA.
      replyLanguages = ['csharp'];
      const readyTagged = (sln: string, loadId: number): void => {
        const ev = parseLoadProgressNotification({
          solutionPath: sln,
          language: 'csharp',
          phase: 'ready',
          loadId,
        });
        assert.ok(ev);
        state.recordLoadProgress(app, ev);
      };
      await loader.load({ path: slnA, name: 'DisabledFs.slnx' });
      const loadIdA = sentLoadIds[sentLoadIds.length - 1] ?? 0;
      state.nextSelectionGeneration(app);
      readyTagged(slnA, loadIdA);
      assert.deepStrictEqual([...app.pendingLoadLanguages.peek()], []);
      assert.strictEqual(summary(), undefined, 'dismissed picker must not drop active loadId');
      await loader.load({ path: slnB, name: 'EarlyReady.slnx' });
      const loadIdB = sentLoadIds[sentLoadIds.length - 1] ?? 0;
      readyTagged(slnB, loadIdA);
      assert.deepStrictEqual([...app.pendingLoadLanguages.peek()], ['csharp']);
      readyTagged(slnB, loadIdB);
      assert.deepStrictEqual([...app.pendingLoadLanguages.peek()], []);
    } finally {
      provider.dispose();
    }
  });
});
