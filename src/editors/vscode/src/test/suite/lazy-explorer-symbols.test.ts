// End-to-end tests for lazy per-project Solution Explorer symbols (GitHub #563).
// Verifies [SE-WORKSPACE-SYMBOLS-REQUEST], [SE-LOADING-FEEDBACK],
// [SE-ACTIVE-EDITOR-SYNC], [PERF-PROGRESSIVE-LOAD], and [VSCODE-REACTIVITY-STATE].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { State, type LanguageClient } from 'vscode-languageclient/node';
import { wireActiveEditorReveal } from '../../explorer-state.js';
import { type SharpLspExtensionApi } from '../../extension.js';
import { normalizePath } from '../../paths';
import * as projectDeps from '../../project-deps-store.js';
import * as state from '../../state.js';
import { SolutionExplorerProvider } from '../../tree.js';
import { type ExplorerNode, NodeType } from '../../tree-nodes.js';
import { EXTENSION_ID, pollUntilResult, removeDirRecursive, mustHave } from './test-helpers';
import { LSP_RESPONSE_MS } from './test-timeouts';
import { nodeLabel } from './tree-node-kit';
import type { App } from '../../app.js';
import { testApp } from './app-kit.js';

const PROJECT_COUNT = 120;
const LAZY_PAYLOAD_LIMIT_BYTES = 200_000;

interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve(value: T): void;
  reject(error: Error): void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

interface GeneratedProject {
  readonly name: string;
  readonly path: string;
  readonly sourcePath: string;
  readonly isFSharp: boolean;
}

function makeRange(line: number): state.LspRange {
  return { start: { line, character: 0 }, end: { line: line + 3, character: 1 } };
}

function makeProjectSymbol(name: string, filePath: string, className: string): state.ProjectNode {
  const leaf: state.SymbolNode = {
    name: className,
    kind: 'Class',
    detail: null,
    access: 'public',
    range: makeRange(2),
    selectionRange: makeRange(2),
    children: [],
  };
  const ns: state.SymbolNode = {
    name,
    kind: 'Namespace',
    detail: null,
    access: null,
    range: makeRange(0),
    selectionRange: makeRange(0),
    children: [leaf],
  };
  const ext = filePath.endsWith('.fs') ? '.fsproj' : '.csproj';
  return {
    name,
    path: path.join(path.dirname(filePath), `${name}${ext}`),
    symbols: [{ file: filePath, symbols: [ns] }],
  };
}

function iconIdOf(node: ExplorerNode | undefined): string {
  return node?.iconPath instanceof vscode.ThemeIcon ? node.iconPath.id : '';
}

function entryKindOf(app: App, projectPath: string): string | undefined {
  return app.projectSymbols.peek().get(normalizePath(projectPath))?.kind;
}

function hasSymbolChild(node: ExplorerNode): boolean {
  return node.children.some(
    (c) => c.nodeType === NodeType.Namespace || c.nodeType === NodeType.Symbol,
  );
}

const waitTick = async (ms = 10): Promise<void> => {
  await new Promise((resolve) => setTimeout(resolve, ms));
};

function write120ProjectSolution(dir: string): {
  readonly slnPath: string;
  readonly projects: readonly GeneratedProject[];
} {
  fs.mkdirSync(dir, { recursive: true });
  const projects: GeneratedProject[] = [];
  const entries: string[] = [];
  for (let i = 0; i < PROJECT_COUNT; i++) {
    const isFSharp = i % 2 === 0;
    const tag = String(i).padStart(3, '0');
    const name = isFSharp ? `Fs${tag}` : `Cs${tag}`;
    const ext = isFSharp ? 'fsproj' : 'csproj';
    const projDir = path.join(dir, name);
    fs.mkdirSync(projDir, { recursive: true });
    const projPath = path.join(projDir, `${name}.${ext}`);
    const sourcePath = path.join(projDir, `Widget${tag}.${isFSharp ? 'fs' : 'cs'}`);
    const items = isFSharp ? `<ItemGroup><Compile Include="Widget${tag}.fs" /></ItemGroup>` : '';
    fs.writeFileSync(
      projPath,
      `<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>${items}</Project>\n`,
    );
    fs.writeFileSync(
      sourcePath,
      isFSharp
        ? `module ${name}.Widget${tag}\nlet compute${tag} x = x + ${String(i)}\n`
        : `namespace ${name};\npublic class Widget${tag} { public int Value() => ${String(i)}; }\n`,
    );
    projects.push({ name, path: projPath, sourcePath, isFSharp });
    entries.push(`  <Project Path="${name}/${name}.${ext}" />`);
  }
  const slnPath = path.join(dir, 'Big120.slnx');
  fs.writeFileSync(slnPath, `<Solution>\n${entries.join('\n')}\n</Solution>\n`);
  return { slnPath, projects };
}

function makeFakeTreeView(): {
  readonly view: vscode.TreeView<ExplorerNode>;
  readonly revealed: { readonly node: ExplorerNode; readonly options: unknown }[];
  readonly disposables: vscode.Disposable[];
} {
  const revealed: { readonly node: ExplorerNode; readonly options: unknown }[] = [];
  const visEmitter = new vscode.EventEmitter<vscode.TreeViewVisibilityChangeEvent>();
  const selEmitter = new vscode.EventEmitter<vscode.TreeViewSelectionChangeEvent<ExplorerNode>>();
  const view = {
    visible: true,
    selection: [],
    onDidChangeVisibility: visEmitter.event,
    onDidChangeSelection: selEmitter.event,
    reveal: async (node: ExplorerNode, options?: unknown) => {
      revealed.push({ node, options });
    },
  } as unknown as vscode.TreeView<ExplorerNode>;
  return { view, revealed, disposables: [visEmitter, selEmitter] };
}

suite('Lazy Explorer Symbols — 120-project memory & reactivity (#563)', () => {
  const app = testApp();
  let tmpRoot = '';

  setup(() => {
    tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-lazy-120-'));
    state.clear(app);
    projectDeps.resetForTests(app);
  });

  teardown(() => {
    state.clear(app);
    app.client.value = undefined;
    projectDeps.resetForTests(app);
    removeDirRecursive(tmpRoot);
  });

  test('120-project lazy load sends lazy:true (<200KB), expands one project with spinner, auto-reveals owner, selectively refreshes, and drops stale replies on switch', async () => {
    const slnA = path.join(tmpRoot, 'SlnA.slnx');
    const slnB = path.join(tmpRoot, 'SlnB.slnx');
    const specs = Array.from({ length: PROJECT_COUNT }, (_, i) => {
      const isFSharp = i % 2 === 0;
      const tag = String(i).padStart(3, '0');
      const name = isFSharp ? `Fs${tag}` : `Cs${tag}`;
      const dir = path.join(tmpRoot, 'slnA', name);
      const ext = isFSharp ? 'fsproj' : 'csproj';
      const srcExt = isFSharp ? 'fs' : 'cs';
      return {
        name,
        path: path.join(dir, `${name}.${ext}`),
        sourcePath: path.join(dir, `Widget${tag}.${srcExt}`),
      };
    });
    const bProject = {
      name: 'OnlyB',
      path: path.join(tmpRoot, 'slnB', 'OnlyB', 'OnlyB.csproj'),
      sourcePath: path.join(tmpRoot, 'slnB', 'OnlyB', 'WidgetB.cs'),
    };

    const workspaceCalls: unknown[] = [];
    const projectCalls: { readonly solution: string; readonly project: string }[] = [];
    const pendingProjectReplies = new Map<string, Deferred<state.ProjectNode>>();
    let refreshRevisionLabel = 'V1';
    let lastWorkspacePayloadBytes = 0;
    let activeSpecs = [...specs];

    const fakeClient = {
      state: State.Running,
      sendRequest: async (method: string, params: Record<string, unknown>) => {
        if (method === 'sharplsp/workspaceSymbols') {
          workspaceCalls.push(params);
          const isB = params['solution'] === slnB;
          const resp: state.WorkspaceSymbolsResponse = {
            projects: isB
              ? [{ name: bProject.name, path: bProject.path, symbols: [] }]
              : activeSpecs.map((s) => ({ name: s.name, path: s.path, symbols: [] })),
            solutionFolders: [],
          };
          lastWorkspacePayloadBytes = Buffer.byteLength(JSON.stringify(resp), 'utf8');
          return resp;
        }
        if (method === 'sharplsp/projectSymbols') {
          const solution = String(params['solution']);
          const project = String(params['project']);
          projectCalls.push({ solution, project });
          const gate = pendingProjectReplies.get(project);
          if (gate !== undefined) return await gate.promise;
          const spec = specs.find((s) => s.path === project);
          assert.ok(spec, `unexpected projectSymbols request for ${project}`);
          return makeProjectSymbol(
            spec.name,
            spec.sourcePath,
            `${spec.name}${refreshRevisionLabel}`,
          );
        }
        throw new Error(`Unexpected LSP request: ${method}`);
      },
    } as unknown as LanguageClient;

    const provider = new SolutionExplorerProvider(app);
    const invalidations: (ExplorerNode | undefined)[] = [];
    const sub = provider.onDidChangeTreeData((node) => {
      invalidations.push(node);
    });
    const fakeTree = makeFakeTreeView();
    const fakeContext = { subscriptions: [] as vscode.Disposable[] } as vscode.ExtensionContext;
    wireActiveEditorReveal(app, fakeContext, fakeTree.view);

    try {
      provider.setClient(fakeClient);
      await provider.loadSolution(slnA);

      // Interaction 1: workspaceSymbols used lazy:true, stayed well under 200 KB,
      // rendered 120 collapsed project rows, and fetched ZERO project symbols yet.
      assert.strictEqual(workspaceCalls.length, 1);
      assert.deepStrictEqual(workspaceCalls[0], { solution: slnA, lazy: true });
      assert.ok(
        lastWorkspacePayloadBytes < LAZY_PAYLOAD_LIMIT_BYTES,
        `120-project lazy payload must be <200KB; got ${String(lastWorkspacePayloadBytes)}B`,
      );
      assert.strictEqual(projectCalls.length, 0, 'initial lazy load fetches 0 projectSymbols');
      assert.strictEqual(app.projectSymbols.peek().size, 0, 'projectSymbols starts empty');
      const roots = (provider.getChildren() as ExplorerNode[] | undefined) ?? [];
      assert.strictEqual(roots.length, 1);
      const projectNodes = roots[0]?.children ?? [];
      assert.strictEqual(projectNodes.length, PROJECT_COUNT);
      for (const proj of projectNodes) {
        assert.strictEqual(
          proj.collapsibleState,
          vscode.TreeItemCollapsibleState.Collapsed,
          `${nodeLabel(proj)} renders collapsed with expand arrow`,
        );
      }

      // Interaction 2: expanding 1 F# project shows loading~spin immediately, coalesces
      // duplicate getChildren calls, and updates ONLY that project node when loaded.
      const fs006 = mustHave(specs[6], 'specs[6]');
      const fs006Node = mustHave(projectNodes[6], 'projectNodes[6]');
      const gateFs006 = deferred<state.ProjectNode>();
      pendingProjectReplies.set(fs006.path, gateFs006);
      invalidations.length = 0;

      const loadingChildren = (provider.getChildren(fs006Node) as ExplorerNode[] | undefined) ?? [];
      assert.strictEqual(app.projectSymbols.peek().get(normalizePath(fs006.path))?.kind, 'loading');
      assert.strictEqual(loadingChildren.length, 1);
      assert.strictEqual(loadingChildren[0]?.nodeType, NodeType.Feedback);
      assert.strictEqual(iconIdOf(loadingChildren[0]), 'loading~spin');
      // Calling getChildren again while in-flight coalesces (no second request).
      provider.getChildren(fs006Node);
      assert.strictEqual(projectCalls.length, 1, 'duplicate expand coalesced to 1 request');
      assert.strictEqual(projectCalls[0]?.project, fs006.path);

      pendingProjectReplies.delete(fs006.path);
      gateFs006.resolve(makeProjectSymbol(fs006.name, fs006.sourcePath, 'Fs006V1'));
      await gateFs006.promise;
      await Promise.resolve();

      assert.strictEqual(app.projectSymbols.peek().get(normalizePath(fs006.path))?.kind, 'loaded');
      assert.ok(
        invalidations.every((n) => n === fs006Node),
        'expanding 1 project only invalidates that project node (no full tree rebuild)',
      );
      assert.strictEqual(
        fs006Node.children[0]?.children[0]?.sortName,
        'Fs006V1',
        'loaded project populated its symbol hierarchy',
      );
      assert.strictEqual(
        projectNodes[7]?.children.length,
        0,
        'sibling unloaded projects stay untouched and unloaded',
      );

      // Interaction 3: error on expand shows error row and does NOT infinite-loop on re-read.
      const cs011 = mustHave(specs[11], 'specs[11]');
      const cs011Node = mustHave(projectNodes[11], 'projectNodes[11]');
      const gateCs011 = deferred<state.ProjectNode>();
      pendingProjectReplies.set(cs011.path, gateCs011);
      provider.getChildren(cs011Node);
      pendingProjectReplies.delete(cs011.path);
      gateCs011.reject(new Error('project parse unavailable'));
      await new Promise((resolve) => setTimeout(resolve, 10));
      assert.strictEqual(app.projectSymbols.peek().get(normalizePath(cs011.path))?.kind, 'error');
      const errChildren = (provider.getChildren(cs011Node) as ExplorerNode[] | undefined) ?? [];
      assert.strictEqual(iconIdOf(errChildren[0]), 'error');
      const callsAfterErr = projectCalls.length;
      provider.getChildren(cs011Node);
      assert.strictEqual(projectCalls.length, callsAfterErr, 'error row must not re-fetch loop');

      // Interaction 4: active-editor reveal auto-loads ONLY the owning unloaded project.
      const cs041 = mustHave(specs[41], 'specs[41]');
      app.activeEditorUri.value = vscode.Uri.file(cs041.sourcePath).toString();
      await pollUntilResult(
        async () => fakeTree.revealed.length,
        (count) => count > 0,
        2_000,
        10,
      );
      assert.strictEqual(projectCalls.at(-1)?.project, cs041.path, 'fetched only owning project');
      assert.strictEqual(
        fakeTree.revealed.at(-1)?.node.sortName,
        'Cs041V1',
        'reveal automatically targeted the owning project symbol once loaded',
      );

      // Interaction 5: doc edit re-fetches ONLY the owning loaded project (0 workspaceSymbols,
      // 0 sibling fetches, 0 calls for unloaded projects); structural refresh drops removed
      // projects' in-flight replies and clears prior errors so a fresh expand retries.
      refreshRevisionLabel = 'EditOnly';
      const wsBeforeDocEdit = workspaceCalls.length;
      const projBeforeDocEdit = projectCalls.length;
      state.scheduleDocumentRefresh(app, fs006.sourcePath, 0);
      await state.refreshPendingChanges(app);
      assert.strictEqual(workspaceCalls.length, wsBeforeDocEdit, 'doc edit skips workspaceSymbols');
      assert.deepStrictEqual(
        projectCalls.slice(projBeforeDocEdit).map((c) => c.project),
        [fs006.path],
        'doc edit re-fetches ONLY the owning loaded project (not Cs041)',
      );
      assert.strictEqual(fs006Node.children[0]?.children[0]?.sortName, 'Fs006EditOnly');
      // Editing a file in an unloaded project issues ZERO requests.
      const projBeforeUnloadedEdit = projectCalls.length;
      state.scheduleDocumentRefresh(app, mustHave(specs[5], 'specs[5]').sourcePath, 0);
      await state.refreshPendingChanges(app);
      assert.strictEqual(projectCalls.length, projBeforeUnloadedEdit, 'unloaded doc edit = 0 RPC');

      const removedProj = mustHave(specs[119], 'specs[119]');
      const removedGate = deferred<state.ProjectNode>();
      pendingProjectReplies.set(removedProj.path, removedGate);
      const row119 = projectNodes[119];
      assert.ok(row119, 'row 119 exists');
      provider.getChildren(row119);
      activeSpecs = specs.slice(0, PROJECT_COUNT - 1);
      refreshRevisionLabel = 'V2';
      const callsBeforeRefresh = projectCalls.length;
      await provider.refresh();
      pendingProjectReplies.delete(removedProj.path);
      removedGate.resolve(makeProjectSymbol(removedProj.name, removedProj.sourcePath, 'Ghost'));
      await removedGate.promise;
      await waitTick();
      assert.strictEqual(
        entryKindOf(app, removedProj.path),
        undefined,
        'removed late reply dropped',
      );
      assert.deepStrictEqual(
        projectCalls
          .slice(callsBeforeRefresh)
          .map((c) => c.project)
          .sort(),
        [cs041.path, fs006.path].sort(),
        'refresh re-fetches ONLY loaded projects',
      );
      const afterRefreshRoots = (provider.getChildren() as ExplorerNode[] | undefined) ?? [];
      assert.strictEqual(
        afterRefreshRoots[0]?.children[6]?.children[0]?.children[0]?.sortName,
        'Fs006V2',
      );
      assert.strictEqual(
        afterRefreshRoots[0]?.children[41]?.children[0]?.children[0]?.sortName,
        'Cs041V2',
      );
      assert.strictEqual(afterRefreshRoots[0]?.children[5]?.children.length, 0);
      assert.strictEqual(entryKindOf(app, cs011.path), undefined, 'refresh clears prior error');
      const retryNode = afterRefreshRoots[0]?.children[11];
      assert.ok(retryNode, 'Cs011 row exists after refresh');
      provider.getChildren(retryNode);
      await pollUntilResult(
        async () => entryKindOf(app, cs011.path),
        (k) => k === 'loaded',
        2_000,
        10,
      );
      assert.strictEqual(retryNode.children[0]?.children[0]?.sortName, 'Cs011V2');

      // Interaction 6: solution switch clears projectSymbols and drops late in-flight replies.
      const cs099 = mustHave(specs[99], 'specs[99]');
      const lateGate = deferred<state.ProjectNode>();
      pendingProjectReplies.set(cs099.path, lateGate);
      const row99 = afterRefreshRoots[0]?.children[99];
      assert.ok(row99, 'row 99 exists after refresh');
      provider.getChildren(row99);
      assert.strictEqual(entryKindOf(app, cs099.path), 'loading');

      await provider.loadSolution(slnB);
      assert.strictEqual(app.projectSymbols.peek().size, 0, 'switch clears projectSymbols');
      pendingProjectReplies.delete(cs099.path);
      lateGate.resolve(makeProjectSymbol(cs099.name, cs099.sourcePath, 'StaleFromA'));
      await lateGate.promise;
      await waitTick();
      assert.strictEqual(app.projectSymbols.peek().size, 0, 'late reply from A dropped');
    } finally {
      app.activeEditorUri.value = undefined;
      for (const d of fakeContext.subscriptions) d.dispose();
      for (const d of fakeTree.disposables) d.dispose();
      sub.dispose();
      provider.dispose();
    }
  });

  test('real host serves 120-project lazy workspaceSymbols (<200KB) and per-project sharplsp/projectSymbols for F# and C#', async function () {
    this.timeout(LSP_RESPONSE_MS * 2);
    const ext = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
    assert.ok(ext, 'SharpLsp extension must be installed');
    const api = await ext.activate();
    const lsp = api.getLspClient();
    assert.ok(lsp?.state === State.Running, 'real LSP client must be running');

    const { slnPath, projects } = write120ProjectSolution(path.join(tmpRoot, 'real-120'));
    const lazyResp = await lsp.sendRequest<state.WorkspaceSymbolsResponse>(
      'sharplsp/workspaceSymbols',
      { solution: slnPath, lazy: true },
    );
    const payloadBytes = Buffer.byteLength(JSON.stringify(lazyResp), 'utf8');
    assert.strictEqual(lazyResp.projects.length, PROJECT_COUNT, 'real host lists all 120 projects');
    assert.ok(
      payloadBytes < LAZY_PAYLOAD_LIMIT_BYTES,
      `real 120-project lazy response must be <200KB; got ${String(payloadBytes)} bytes`,
    );
    for (const proj of lazyResp.projects) {
      assert.strictEqual(proj.symbols.length, 0, `${proj.name} has no inline symbols in lazy mode`);
    }

    // Load into live explorerProvider and expand 1 C# project + 1 F# project.
    const csTarget = mustHave(
      projects.find((p) => !p.isFSharp),
      'projects.find((p) => !p.isFSharp)',
    );
    const fsTarget = mustHave(
      projects.find((p) => p.isFSharp),
      'projects.find((p) => p.isFSharp)',
    );
    try {
      await api.explorerProvider.loadSolution(slnPath);
      const roots = (api.explorerProvider.getChildren() as ExplorerNode[] | undefined) ?? [];
      assert.strictEqual(roots[0]?.children.length, PROJECT_COUNT);
      const csNode = roots[0]?.children.find((n) => n.projectFilePath === csTarget.path);
      const fsNode = roots[0]?.children.find((n) => n.projectFilePath === fsTarget.path);
      assert.ok(csNode && fsNode, 'both target project rows exist in live tree');

      api.explorerProvider.getChildren(csNode);
      await pollUntilResult(async () => hasSymbolChild(csNode), Boolean, LSP_RESPONSE_MS, 50);
      api.explorerProvider.getChildren(fsNode);
      await pollUntilResult(async () => hasSymbolChild(fsNode), Boolean, LSP_RESPONSE_MS, 50);

      const untouched = roots[0]?.children.filter(
        (n) => n.projectFilePath !== csTarget.path && n.projectFilePath !== fsTarget.path,
      );
      assert.strictEqual(untouched?.length, PROJECT_COUNT - 2);
      for (const other of untouched ?? []) {
        assert.strictEqual(
          other.children.filter((c) => c.nodeType !== NodeType.DependencyFolder).length,
          0,
          `${nodeLabel(other)} stayed unloaded`,
        );
      }
    } finally {
      api.explorerProvider.clear();
    }
  });
});
