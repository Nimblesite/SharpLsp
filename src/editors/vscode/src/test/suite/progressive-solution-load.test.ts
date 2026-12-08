/**
 * Progressive background solution loading, per-project spinners, view-title
 * progress bar, status bar progress, stale A->B switch isolation, failure
 * teardown, `Loading solution…` hover, and 120-project burst / memory bounds.
 * Implements [PERF-PROGRESSIVE-LOAD], [SE-LOADING-FEEDBACK], [HOVER-ERRORS],
 * and [VSCODE-REACTIVITY-WATCHERS].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { State, type LanguageClient } from 'vscode-languageclient/node';
import { buildInitializationOptions, soleSolutionInDirectory } from '../../solution-load.js';
import { VIEW_SOLUTION_EXPLORER } from '../../constants.js';
import type { SharpLspExtensionApi } from '../../extension.js';
import {
  loadingHoverMessage,
  type LoadProgressNotification,
  parseLoadProgressNotification,
  wireLoadProgressBar,
} from '../../load-progress.js';
import { projectDependencies } from '../../project-deps-store.js';
import * as state from '../../state.js';
import { ServerState, SharpLspStatusBar } from '../../status.js';
import { SolutionExplorerProvider } from '../../tree.js';
import { type ExplorerNode } from '../../tree-nodes.js';
import { buildNonSymbolTooltip } from '../../tree-tooltip.js';
import { recordProgress } from './progress-kit';
import { EXTENSION_ID, pollUntilResult, removeDirRecursive } from './test-helpers';
import { COMMAND_MS, LSP_RESPONSE_MS } from './test-timeouts';
import { nodeLabel } from './tree-node-kit';

const MINIMAL_PROJ = `<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>
</Project>`;

function iconIdOf(node: ExplorerNode): string {
  return node.iconPath instanceof vscode.ThemeIcon ? node.iconPath.id : '';
}

function makeFakeProject(
  root: string,
  name: string,
  ext: '.csproj' | '.fsproj',
): state.ProjectNode {
  const dir = path.join(root, name);
  fs.mkdirSync(dir, { recursive: true });
  const projPath = path.join(dir, `${name}${ext}`);
  fs.writeFileSync(projPath, MINIMAL_PROJ);
  const pos = (line: number, character: number) => ({ line, character });
  return {
    name,
    path: projPath,
    symbols: [
      {
        file: path.join(dir, ext === '.fsproj' ? 'Library.fs' : 'Class1.cs'),
        symbols: [
          {
            name: `${name}Ns`,
            kind: 'Namespace',
            detail: null,
            access: null,
            range: { start: pos(0, 0), end: pos(5, 1) },
            selectionRange: { start: pos(0, 10), end: pos(0, 18) },
            children: [
              {
                name: `${name}Type`,
                kind: 'Class',
                detail: null,
                access: 'public',
                range: { start: pos(1, 0), end: pos(4, 1) },
                selectionRange: { start: pos(1, 13), end: pos(1, 21) },
                children: [],
              },
            ],
          },
        ],
      },
    ],
  };
}

function progressEvent(
  solutionPath: string,
  language: 'csharp' | 'fsharp',
  phase: 'restoring' | 'loading' | 'loaded' | 'ready' | 'failed',
  project?: string,
  done = 0,
  total = 1,
): LoadProgressNotification {
  return {
    solutionPath,
    language,
    phase,
    ...(project !== undefined ? { project } : {}),
    done,
    total,
  };
}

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

function waitMs(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

suite('Progressive Background Solution Load [PERF-PROGRESSIVE-LOAD] [SE-LOADING-FEEDBACK]', () => {
  let tmpRoot: string;
  let savedClient: LanguageClient | undefined;
  let savedServerState: ServerState;

  setup(() => {
    tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-prog-'));
    savedClient = state.client.peek();
    savedServerState = state.serverState.peek();
    state.clear();
  });

  teardown(() => {
    state.clear();
    state.client.value = savedClient;
    state.serverState.value = savedServerState;
    removeDirRecursive(tmpRoot);
  });

  test('streams per-project spinners, progress bar, status bar, and allows expanding loaded projects while siblings load', async function () {
    this.timeout(COMMAND_MS);
    const sln = path.join(tmpRoot, 'Mixed.sln');
    const fsProj = makeFakeProject(tmpRoot, 'FsCore', '.fsproj');
    const csProj = makeFakeProject(tmpRoot, 'CsWeb', '.csproj');
    const provider = new SolutionExplorerProvider();
    const statusBar = new SharpLspStatusBar();
    const progress = recordProgress();
    const bar = wireLoadProgressBar(state.loadPhase, state.loadProgress);

    try {
      statusBar.setState(ServerState.Running);
      state.solutionPath.value = sln;

      // Interaction 1: early loadProgress arrives BEFORE workspaceSymbols — tree shows
      // solution root + spinning project nodes instead of a single solution-wide spinner.
      state.recordLoadProgress(progressEvent(sln, 'fsharp', 'restoring', fsProj.path));
      state.recordLoadProgress(progressEvent(sln, 'csharp', 'restoring', csProj.path));
      await waitMs(60);

      const earlyRoots = (provider.getChildren() as ExplorerNode[]) ?? [];
      assert.strictEqual(earlyRoots.length, 1, 'progressive tree renders solution root');
      assert.strictEqual(earlyRoots[0]?.contextValue, 'solution');
      assert.strictEqual(earlyRoots[0]?.children.length, 2, 'both announced projects appear early');
      for (const child of earlyRoots[0]?.children ?? []) {
        assert.strictEqual(iconIdOf(child), 'loading~spin', `${nodeLabel(child)} spins restoring`);
        assert.strictEqual(child.description, 'restoring…');
        assert.strictEqual(
          child.command?.command,
          'vscode.open',
          'progressive placeholder project row opens its project file on click',
        );
      }
      assert.ok(
        progress.calls.some(
          (c) =>
            typeof c.options.location === 'object' &&
            'viewId' in c.options.location &&
            c.options.location.viewId === VIEW_SOLUTION_EXPLORER,
        ),
        'view-title progress bar opens on Solution Explorer',
      );
      assert.ok(
        statusBar.text.includes('$(loading~spin)') && statusBar.text.includes('Restoring 0/2'),
        `status bar shows restoring progress; got: ${statusBar.text}`,
      );

      // Interaction 2: workspaceSymbols arrives + FsCore finishes loading while CsWeb still loads.
      // FsCore must show cyan project icon AND expandable children while CsWeb keeps spinning.
      state.symbolsState.value = { kind: 'loaded', response: { projects: [fsProj, csProj] } };
      state.recordLoadProgress(progressEvent(sln, 'fsharp', 'loaded', fsProj.path, 1, 1));
      state.recordLoadProgress(progressEvent(sln, 'csharp', 'loading', csProj.path, 0, 1));
      await waitMs(60);

      const loadedRoots = (provider.getChildren() as ExplorerNode[]) ?? [];
      const [fsNode, csNode] = loadedRoots[0]?.children ?? [];
      assert.ok(fsNode && csNode, 'both project nodes exist in loaded tree');
      assert.strictEqual(iconIdOf(fsNode), 'project', 'loaded F# project stops spinning');
      assert.strictEqual(fsNode.description, '', 'loaded project clears description');
      const fsChildren = (provider.getChildren(fsNode) as ExplorerNode[]) ?? [];
      assert.ok(
        fsChildren.some((c) => nodeLabel(c) === 'FsCoreNs'),
        'loaded project expands immediately while sibling still loads',
      );
      assert.strictEqual(iconIdOf(csNode), 'loading~spin', 'sibling C# project still spins');
      assert.strictEqual(csNode.description, 'loading…');
      assert.ok(
        statusBar.text.includes('Loading 1/2'),
        `status bar aggregates 1/2 projects; got: ${statusBar.text}`,
      );

      // Interaction 3: host sends terminal `ready` notifications WITHOUT done/total counters.
      const fsReady = parseLoadProgressNotification({
        solutionPath: sln,
        language: 'fsharp',
        phase: 'ready',
      });
      const csReady = parseLoadProgressNotification({
        solutionPath: sln,
        language: 'csharp',
        phase: 'ready',
      });
      assert.ok(fsReady && csReady, 'terminal ready without counters parses cleanly');
      state.recordLoadProgress(fsReady);
      state.recordLoadProgress(csReady);
      await waitMs(60);

      assert.strictEqual(iconIdOf(csNode), 'project', 'C# project settles to project icon');
      assert.strictEqual(csNode.description, '', 'C# project clears loading description');
      assert.ok(
        statusBar.text.includes('$(flame)'),
        `status bar returns to Running flame; got: ${statusBar.text}`,
      );
      assert.ok(
        progress.calls.every((call) => call.settledAt !== undefined),
        'view-title progress bar settles cleanly on ready',
      );
    } finally {
      bar.dispose();
      progress.restore();
      statusBar.dispose();
      provider.dispose();
    }
  });

  test('switching A->B mid-load ignores stale A symbols/progress and language failure settles progress cleanly', async function () {
    this.timeout(COMMAND_MS);
    const slnA = path.join(tmpRoot, 'Alpha.sln');
    const slnB = path.join(tmpRoot, 'Beta.sln');
    const projA = makeFakeProject(tmpRoot, 'AlphaProj', '.fsproj');
    const projB = makeFakeProject(tmpRoot, 'BetaProj', '.csproj');
    const deferredA = deferred<state.WorkspaceSymbolsResponse>();
    const fakeClient = {
      state: State.Running,
      sendRequest: async (_method: string, params: { solution: string }) => {
        if (params.solution === slnA) return await deferredA.promise;
        return { projects: [projB] };
      },
    } as unknown as LanguageClient;

    const provider = new SolutionExplorerProvider();
    const statusBar = new SharpLspStatusBar();
    const progress = recordProgress();
    const bar = wireLoadProgressBar(state.loadPhase, state.loadProgress);

    try {
      statusBar.setState(ServerState.Running);
      state.client.value = fakeClient;

      // Interaction 1: begin loading A (symbols request remains in flight) + A progress active.
      const loadA = state.loadSolution(slnA);
      state.recordLoadProgress(progressEvent(slnA, 'fsharp', 'restoring', projA.path));

      // Interaction 2: switch mid-load to B — B finishes immediately.
      await state.loadSolution(slnB);
      state.recordLoadProgress(progressEvent(slnB, 'csharp', 'loading', projB.path));

      // Interaction 3: stale A loadProgress AND stale A workspaceSymbols finish AFTER B!
      state.recordLoadProgress(progressEvent(slnA, 'fsharp', 'restoring', projA.path, 1, 1));
      deferredA.resolve({ projects: [projA] });
      await loadA;
      await waitMs(60);

      assert.strictEqual(state.solutionPath.value, slnB, 'active solution remains B');
      assert.strictEqual(state.symbolsState.value.kind, 'loaded');
      if (state.symbolsState.value.kind === 'loaded') {
        assert.deepStrictEqual(
          state.symbolsState.value.response.projects.map((p) => p.name),
          ['BetaProj'],
          'stale A workspaceSymbols MUST NOT overwrite B',
        );
      }
      assert.strictEqual(
        state.loadProgress.value?.solutionPath,
        slnB,
        'stale A loadProgress MUST NOT reset B progress',
      );

      // Interaction 4: C# language fails on B without counters -> warning icon, tooltip, settled bar.
      const failed = parseLoadProgressNotification({
        solutionPath: slnB,
        language: 'csharp',
        phase: 'failed',
        message: 'MSBuild evaluation failed',
      });
      assert.ok(failed, 'terminal failure without counters parses cleanly');
      state.recordLoadProgress(failed);
      await waitMs(60);

      const roots = (provider.getChildren() as ExplorerNode[]) ?? [];
      const bNode = roots[0]?.children[0];
      assert.ok(bNode, 'B project row remains visible on failure');
      assert.strictEqual(iconIdOf(bNode), 'warning', 'failed project shows warning icon');
      assert.strictEqual(bNode.description, 'load failed', 'failed project labels failure');
      const tooltip = buildNonSymbolTooltip(bNode);
      assert.ok(
        tooltip?.value.includes('MSBuild evaluation failed'),
        `tooltip carries failure message; got: ${String(tooltip?.value)}`,
      );
      assert.ok(
        statusBar.text.includes('$(flame)'),
        `status bar settles after failure; got: ${statusBar.text}`,
      );
      assert.ok(
        progress.calls.every((call) => call.settledAt !== undefined),
        'view-title progress bar never wedges on language failure',
      );
    } finally {
      bar.dispose();
      progress.restore();
      statusBar.dispose();
      provider.dispose();
    }
  });

  test('120-project solution batches projectDeps once, triggers zero full rebuilds on 240 progress bursts, and bounds memory', async function () {
    this.timeout(COMMAND_MS * 2);

    const projectCount = 120;
    const sln = path.join(tmpRoot, 'Enterprise120.sln');
    const projects: state.ProjectNode[] = [];
    for (let i = 0; i < projectCount; i += 1) {
      const ext = i % 2 === 0 ? '.fsproj' : '.csproj';
      projects.push(makeFakeProject(tmpRoot, `Svc${String(i).padStart(3, '0')}`, ext));
    }

    const provider = new SolutionExplorerProvider();
    let depsPublishes = 0;
    const unsubDeps = projectDependencies.subscribe(() => {
      depsPublishes += 1;
    });
    let fullRebuilds = 0;
    let granularUpdates = 0;
    const treeSub = provider.onDidChangeTreeData((node) => {
      if (node === undefined) fullRebuilds += 1;
      else granularUpdates += 1;
    });

    try {
      // Interaction 1: initial load of 120 projects -> 1 batched deps publish + 1 tree build.
      state.solutionPath.value = sln;
      fullRebuilds = 0;
      state.symbolsState.value = { kind: 'loaded', response: { projects } };

      assert.strictEqual(depsPublishes, 1, '120 projects batch into exactly 1 projectDeps publish');
      assert.strictEqual(fullRebuilds, 1, '120 projects trigger exactly 1 full tree build');
      const roots = (provider.getChildren() as ExplorerNode[]) ?? [];
      const originalProjectNodes = [...(roots[0]?.children ?? [])];
      assert.strictEqual(originalProjectNodes.length, projectCount, 'all 120 projects rendered');

      // Interaction 2: burst 240 progress events (120 restoring + 120 loaded + 2 ready).
      const beforeHeap = process.memoryUsage().heapUsed;
      const startedAt = Date.now();
      for (const phase of ['restoring', 'loaded'] as const) {
        for (let i = 0; i < projectCount; i += 1) {
          const lang = i % 2 === 0 ? 'fsharp' : 'csharp';
          state.recordLoadProgress(
            progressEvent(
              sln,
              lang,
              phase,
              projects[i]!.path,
              Math.floor(i / 2) + 1,
              projectCount / 2,
            ),
          );
        }
        if (phase === 'restoring') await waitMs(60);
      }
      state.recordLoadProgress(progressEvent(sln, 'fsharp', 'ready', undefined, 60, 60));
      state.recordLoadProgress(progressEvent(sln, 'csharp', 'ready', undefined, 60, 60));
      const burstMs = Date.now() - startedAt;

      assert.strictEqual(
        fullRebuilds,
        1,
        `240 progress events MUST trigger 0 extra full tree rebuilds; saw ${String(fullRebuilds - 1)}`,
      );
      assert.ok(granularUpdates > 0, 'granular single-node updates refreshed project icons');
      assert.ok(burstMs < 5_000, `120-project burst must stay fast; took ${String(burstMs)}ms`);

      const afterRoots = (provider.getChildren() as ExplorerNode[]) ?? [];
      assert.strictEqual(
        afterRoots[0]?.children[0],
        originalProjectNodes[0],
        'project ExplorerNode object identity preserved so user expansions never collapse',
      );
      for (const child of afterRoots[0]?.children ?? []) {
        assert.strictEqual(iconIdOf(child), 'project', `${nodeLabel(child)} settled`);
        assert.strictEqual(child.description, '');
      }

      // Interaction 3: switching to a fresh 120-project solution while projectDeps is already
      // tracked triggers only 1 deps publish + 1 tree rebuild, and repeated cycles bound heap.
      const altProjects: state.ProjectNode[] = [];
      for (let i = 0; i < projectCount; i += 1) {
        const ext = i % 2 === 0 ? '.fsproj' : '.csproj';
        altProjects.push(makeFakeProject(tmpRoot, `Alt${String(i).padStart(3, '0')}`, ext));
      }
      const altSln0 = path.join(tmpRoot, 'Alt120.sln');
      state.prepareSolutionSwitch(altSln0);
      state.solutionPath.value = altSln0;
      const rebuildsBeforeSwitch = fullRebuilds;
      const depsBeforeSwitch = depsPublishes;
      state.symbolsState.value = { kind: 'loaded', response: { projects: altProjects } };
      assert.strictEqual(depsPublishes - depsBeforeSwitch, 1, 'switch batches 120 new deps once');
      assert.strictEqual(fullRebuilds - rebuildsBeforeSwitch, 1, 'switch rebuilds tree once');

      for (let cycle = 0; cycle < 5; cycle += 1) {
        const altSln = path.join(tmpRoot, `Cycle${String(cycle)}.sln`);
        state.prepareSolutionSwitch(altSln);
        state.solutionPath.value = altSln;
        for (let i = 0; i < projectCount; i += 1) {
          const lang = i % 2 === 0 ? 'fsharp' : 'csharp';
          state.recordLoadProgress(
            progressEvent(altSln, lang, 'loaded', projects[i]!.path, Math.floor(i / 2) + 1, 60),
          );
        }
        state.recordLoadProgress(progressEvent(altSln, 'fsharp', 'ready', undefined, 60, 60));
        state.recordLoadProgress(progressEvent(altSln, 'csharp', 'ready', undefined, 60, 60));
      }
      state.clear();
      assert.strictEqual(state.loadProgress.value, undefined, 'clear releases loadProgress map');
      const heapDeltaMb = (process.memoryUsage().heapUsed - beforeHeap) / (1024 * 1024);
      assert.ok(
        heapDeltaMb < 64,
        `repeated 120-project progress cycles must stay under 64 MiB heap growth; got ${heapDeltaMb.toFixed(1)} MiB`,
      );
    } finally {
      unsubDeps();
      treeSub.dispose();
      provider.dispose();
    }
  });

  test('loadingHoverMessage answers promptly until language ready, and buildInitializationOptions carries solutionPath', async function () {
    this.timeout(LSP_RESPONSE_MS);
    const sln = path.join(tmpRoot, 'HoverTest.sln');
    const fsProj = makeFakeProject(tmpRoot, 'FsApp', '.fsproj');

    // Interaction 1: early loadPhase=loading before first host loadProgress promptly says
    // "Loading solution…", then per-language loadProgress scopes it per language.
    const earlyPhase = state.beginLoading(sln);
    assert.strictEqual(
      loadingHoverMessage(state.loadPhase.peek(), state.loadProgress.peek(), 'fsharp'),
      'Loading solution…',
      'loadPhase=loading provides immediate hover fallback before first host loadProgress arrives',
    );
    state.endLoadPhase(earlyPhase);

    state.solutionPath.value = sln;
    state.recordLoadProgress(progressEvent(sln, 'fsharp', 'restoring', fsProj.path, 0, 2));
    const duringLoad = loadingHoverMessage(
      state.loadPhase.peek(),
      state.loadProgress.peek(),
      'fsharp',
    );
    assert.ok(
      duringLoad?.startsWith('Loading solution…'),
      `F# hover during load must promptly say Loading solution…; got: ${String(duringLoad)}`,
    );
    assert.strictEqual(
      loadingHoverMessage(state.loadPhase.peek(), state.loadProgress.peek(), 'csharp'),
      undefined,
      'idle language proceeds directly to semantic hover',
    );

    // Interaction 2: per-project `loaded` still holds IPC until language `ready`, so Loading hover
    // stays active until terminal `ready` frees the compiler for normal semantic hover.
    state.recordLoadProgress(progressEvent(sln, 'fsharp', 'loaded', fsProj.path, 1, 2));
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

    // Interaction 3: malformed wire events are rejected safely; initializationOptions includes solutionPath.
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
    assert.strictEqual(
      soleSolutionInDirectory(soleDir),
      soleSln,
      'sole root solution auto-resolves',
    );
    fs.writeFileSync(path.join(soleDir, 'Second.slnx'), '<Solution />');
    assert.strictEqual(
      soleSolutionInDirectory(soleDir),
      undefined,
      'multiple root solutions stay ambiguous for the picker',
    );

    // Interaction 4: live extension E2E — load real TestFixtures.sln and verify explorer + hover.
    const ext = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
    assert.ok(ext, 'SharpLsp extension must be installed');
    const api = await ext.activate();
    const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    assert.ok(root, 'fixture workspace folder exists');
    const fixtureSln = path.join(root, 'TestFixtures.sln');
    await api.explorerProvider.loadSolution(fixtureSln);
    const liveRoots = await pollUntilResult(
      async () => (api.explorerProvider.getChildren() as ExplorerNode[] | undefined) ?? [],
      (nodes) => nodes.some((n) => n.contextValue === 'solution'),
      LSP_RESPONSE_MS,
      250,
    );
    assert.strictEqual(nodeLabel(liveRoots[0]!), 'TestFixtures.sln');
    assert.ok(
      (liveRoots[0]?.children.length ?? 0) >= 2,
      'live TestFixtures.sln renders both C# and F# projects',
    );
  });
});
