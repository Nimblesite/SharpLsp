/**
 * COARSE end-to-end coverage for the Solution Explorer tree + supporting modules.
 *
 * Project HARD RULE (AGENTS.md): "No unit tests. Only COARSE e2e tests." These
 * suites re-express previously-archived unit behaviour as REAL flows: they load
 * the committed fixture solution into the LIVE `api.explorerProvider`, walk the
 * real tree produced by the real LSP, and drive the real registered commands.
 *
 * Modules exercised end-to-end through these flows:
 *   - src/tree.ts            (SolutionExplorerProvider, ExplorerNode, buildQualifiedName,
 *                             getTreeItem/getChildren/getParent/findNodeForUri, sorting,
 *                             resolveTreeItem hover tooltips, refresh/clear)
 *   - src/tree-tooltip.ts    (buildNonSymbolTooltip via getTreeItem(node).tooltip /
 *                             resolveTreeItem; SYMBOL_CONTEXT_VALUES on real nodes)
 *   - src/state.ts           (SORT_CYCLE, cycleSortOrder, reactive sortOrder /
 *                             solutionPath / symbolsState signals, loadSolution/clear)
 *   - src/config.ts          (every getter, with set/restore round-trips)
 *   - src/solution.ts        (toSolutionSelections sorting, findSolutions, selectSolution
 *                             driven via a ui-stubbed quickPick)
 *   - src/result.ts          (ok/err consumed inside a real findSolutions-backed flow)
 *   - src/platform.ts        (detectRuntimePlatform within binary discovery)
 *   - src/constants.ts /
 *     src/channel-guard.ts   (showOutput / showTraceOutput touch the guarded channel)
 *
 * SETTINGS-RESTORE STRATEGY: any `sharplsp.*` setting changed here is restored to
 * its ORIGINAL `inspect(key)?.workspaceValue` in a `finally` (undefined removes the
 * key) so the committed `test-fixtures/workspace/.vscode/settings.json` stays
 * pristine — never `cfg.get`, which would persist defaults into the fixture.
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import {
  closeAllEditors,
  openCSharpFile,
  pollUntilResult,
  setupLspTestSuite,
  teardownLspTestSuite,
  pollSymbols,
  assertContainsAll,
  requireAt,
} from './test-helpers';
import { installUiStubs, type UiStubs } from './ui-stubs';
import { buildQualifiedName } from '../../tree-build.js';
import { buildNonSymbolTooltip, SYMBOL_CONTEXT_VALUES } from '../../tree-tooltip.js';
import * as state from '../../state.js';
import { SortOrder, SORT_CYCLE } from '../../state.js';
import { effect } from '../../signals.js';
import * as config from '../../config.js';
import { findSolutions, toSolutionSelections } from '../../solution.js';
import { ok, err, type Result } from '../../result.js';
import { detectRuntimePlatform } from '../../platform.js';
import { CONFIG_SECTION } from '../../constants.js';
import { ACTIVATION_MS, COMMAND_MS, LSP_RESPONSE_MS } from './test-timeouts';
import { assertDottedName, assertRuns } from './context-menu-kit';
import { expandProjects, type ExplorerProvider } from './explorer-kit';
import { sharpLspExtension } from './extension-manifest-kit';
import {
  nodeLabel,
  findByLabel,
  findByContext,
  walkTree,
  labelledSymbol,
  requireNodeWhere,
} from './tree-node-kit';
import type { App } from '../../app.js';
import { testApp } from './app-kit.js';

// ── Shared tree-node shape (the real ExplorerNode, viewed structurally) ──────

interface TreeNode extends vscode.TreeItem {
  readonly nodeType?: string;
  readonly children?: TreeNode[];
  readonly sortName?: string;
  readonly access?: string;
  readonly symbolKind?: string;
  readonly symbolUri?: string;
  readonly contextValue?: string;
  readonly parent?: TreeNode;
}

const FIXTURE_DIR = path.resolve(__dirname, '../../../test-fixtures/workspace');
const FIXTURE_SLN = path.join(FIXTURE_DIR, 'TestFixtures.sln');

/** The exported provider as these suites drive it: the shared surface plus tree items. */
type Provider = ExplorerProvider<TreeNode> & {
  getTreeItem(element: TreeNode): vscode.TreeItem;
  onDidChangeTreeData: vscode.Event<unknown>;
};

/** The extension's exported Solution Explorer provider, asserted present. */
function getProvider(): Provider {
  const api = sharpLspExtension().exports as { explorerProvider?: Provider } | undefined;
  assert.ok(api?.explorerProvider, 'Extension must export explorerProvider');
  return api.explorerProvider;
}

/** The tree's root nodes, asserted non-empty. */
function requireRoots(provider: Provider): TreeNode[] {
  const roots = provider.getChildren();
  assert.ok(roots !== undefined && roots.length > 0, 'tree must have at least one root');
  return roots;
}

/** `node`'s qualified name, as `sharplsp.copyQualifiedName` computes it. */
function qualified(node: TreeNode): string {
  return buildQualifiedName(node as unknown as Parameters<typeof buildQualifiedName>[0]);
}

/** The non-symbol tooltip `node` renders, if any (symbol nodes render via LSP hover). */
function tooltipOf(app: App, node: TreeNode): vscode.MarkdownString | undefined {
  return buildNonSymbolTooltip(app, node as never);
}

/** Load `slnPath`, refresh, and poll until a node labelled `label` appears in the tree. */
async function loadUntil(
  provider: Provider,
  slnPath: string,
  label: string,
  timeoutMs = 60_000,
): Promise<void> {
  await provider.loadSolution(slnPath);
  await provider.refresh();
  await pollUntilResult(
    async () => {
      const roots = provider.getChildren();
      const found = findByLabel(roots, label);
      if (found !== undefined) return found;
      expandProjects(provider, roots);
      return findByLabel(provider.getChildren(), label);
    },
    (node) => node !== undefined,
    timeoutMs,
    1_000,
  );
}

/** Load the committed fixture solution and wait until its symbols populate. */
async function loadFixtureSolution(provider: Provider): Promise<void> {
  // Warm Roslyn against a real fixture file so workspaceSymbols has content.
  const calcUri = vscode.Uri.file(path.join(FIXTURE_DIR, 'Calculator.cs'));
  await vscode.workspace.openTextDocument(calcUri).then((d) => vscode.window.showTextDocument(d));

  await loadUntil(provider, FIXTURE_SLN, 'Calculator');
}

/** The reveal surface of the live provider the active-editor sync drives (issue #118). */
interface RevealProvider extends Provider {
  findNodeForUri(uri: string): TreeNode | undefined;
  getParent(node: TreeNode): TreeNode | undefined;
}

/** The live provider viewed through that reveal surface: the same object, richer type. */
function liveExplorer(): RevealProvider {
  return getProvider() as RevealProvider;
}

/**
 * Bind `assign` (when given) to the committed fixture solution's provider for
 * the enclosing suite: loaded and settled in `suiteSetup`, then cleared down
 * and its sort order restored after the last test so the next suite starts
 * from a clean tree.
 */
function useFixtureTree(app: App, prefix: string, assign?: (provider: Provider) => void): void {
  let tmpDir = '';
  let provider: Provider | undefined;
  suiteSetup(async function () {
    this.timeout(ACTIVATION_MS);
    tmpDir = (await setupLspTestSuite(prefix)).tmpDir;
    provider = getProvider();
    await loadFixtureSolution(provider);
    assign?.(provider);
  });
  suiteTeardown(async () => {
    provider?.clear();
    app.sortOrder.value = SortOrder.Alphabetical;
    await closeAllEditors();
    teardownLspTestSuite(tmpDir);
  });
}

// ─────────────────────────────────────────────────────────────────
// Suite 1 — tree.ts: real solution walk, qualified names, getTreeItem
// ─────────────────────────────────────────────────────────────────

suite('Tree E2E — real fixture solution walk', () => {
  const app = testApp();
  let provider: Provider;

  useFixtureTree(app, 'tree-walk-', (loaded) => {
    provider = loaded;
  });

  teardown(async () => {
    await closeAllEditors();
  });

  test('solution root → project → namespace → class → method chain is well formed', () => {
    const roots = requireRoots(provider);

    const solution = roots[0];
    assert.ok(solution, 'solution root must exist');
    assert.strictEqual(solution.contextValue, 'solution', 'root is the solution node');
    assert.strictEqual(
      nodeLabel(solution),
      'TestFixtures.sln',
      'solution label is the .sln basename',
    );
    assert.strictEqual(
      solution.collapsibleState,
      vscode.TreeItemCollapsibleState.Expanded,
      'solution root must be expanded',
    );

    // getChildren(solution) must return the SAME array as solution.children.
    assert.strictEqual(
      provider.getChildren(solution),
      solution.children,
      'getChildren(element) returns the element children, not the roots',
    );

    const project = findByContext(roots, 'project');
    assert.ok(project, 'a project node must exist under the solution');
    assert.ok(
      nodeLabel(project).includes('TestFixtures'),
      `project label should mention TestFixtures, got '${nodeLabel(project)}'`,
    );

    const calcClass = requireNodeWhere(
      roots,
      labelledSymbol('Calculator', 'symbol.class'),
      'Calculator class node must exist',
    );

    requireNodeWhere(
      calcClass.children,
      labelledSymbol('Add', 'symbol.method'),
      'Add method must be a child of Calculator',
    );
  });

  test('buildQualifiedName threads Namespace.Class.Member for real nodes', () => {
    const roots = provider.getChildren();

    const ns = requireNodeWhere(
      roots,
      (node) => node.contextValue === 'symbol.namespace',
      'a namespace node must exist',
    );
    // A namespace qualifies to just its own name (project ancestor is skipped).
    assert.strictEqual(
      qualified(ns),
      ns.sortName,
      'namespace qualified name is its own name (no project/solution leak)',
    );

    const calcClass = requireNodeWhere(
      roots,
      labelledSymbol('Calculator', 'symbol.class'),
      'Calculator class node must exist',
    );
    const classQualified = qualified(calcClass);
    assert.ok(
      classQualified.endsWith('Calculator'),
      `class qualified name should end with Calculator, got '${classQualified}'`,
    );
    assertDottedName(classQualified);

    const addMethod = requireNodeWhere(
      calcClass.children,
      labelledSymbol('Add', 'symbol.method'),
      'Add method must exist',
    );
    const methodQualified = qualified(addMethod);
    assert.strictEqual(
      methodQualified,
      `${classQualified}.Add`,
      'method qualified name = class qualified name + .Add',
    );

    // The project/solution names must never leak into a qualified name.
    assert.ok(
      !methodQualified.includes('TestFixtures.sln'),
      'solution name must not appear in qualified name',
    );
  });

  test('getTreeItem returns the node identity and every symbol node carries a symbol contextValue', () => {
    const roots = requireRoots(provider);

    const solution = requireAt(roots, 0, 'the solution root');
    assert.strictEqual(
      provider.getTreeItem(solution),
      solution,
      'getTreeItem is identity for the solution root',
    );

    const calcClass = requireNodeWhere(
      roots,
      labelledSymbol('Calculator', 'symbol.class'),
      'Calculator class node must exist',
    );
    assert.strictEqual(provider.getTreeItem(calcClass), calcClass, 'getTreeItem is identity');

    // Every node with a symbol kind must map to a SYMBOL_CONTEXT_VALUES entry.
    let symbolNodes = 0;
    const bad: string[] = [];
    walkTree(roots, (node) => {
      if (node.symbolKind !== undefined && node.symbolKind !== '') {
        symbolNodes++;
        const expected = SYMBOL_CONTEXT_VALUES[node.symbolKind] ?? 'symbol.unknown';
        if (node.contextValue !== expected) {
          bad.push(`${nodeLabel(node)}: ${String(node.contextValue)} != ${expected}`);
        }
      }
    });
    assert.ok(symbolNodes > 0, 'must encounter symbol nodes');
    assert.deepStrictEqual(
      bad,
      [],
      `contextValue must match SYMBOL_CONTEXT_VALUES: ${bad.join(', ')}`,
    );
  });

  test('the interface and enum from the fixture appear with correct context values', () => {
    const roots = provider.getChildren();

    // The fixture project compiles MULTIPLE interfaces (ICalculator + IShape) and
    // enums (Operation + Color), so we must match by BOTH context value AND label
    // rather than taking whichever the tree happens to list first.
    requireNodeWhere(
      roots,
      labelledSymbol('ICalculator', 'symbol.interface'),
      'ICalculator interface node must exist with contextValue symbol.interface',
    );

    requireNodeWhere(
      roots,
      labelledSymbol('Operation', 'symbol.enum'),
      'Operation enum node must exist with contextValue symbol.enum',
    );

    const enumMember = findByContext(roots, 'symbol.enumMember');
    assert.ok(enumMember, 'an enum member node (Add/Subtract/Multiply/Divide) must exist');
  });
});

// ─────────────────────────────────────────────────────────────────
// Suite 2 — tree-tooltip.ts: real tooltips via getTreeItem / SYMBOL_CONTEXT_VALUES
// ─────────────────────────────────────────────────────────────────

suite('Tree Tooltip E2E — non-symbol tooltips and context-value mapping', () => {
  const app = testApp();
  let tmpDir: string;
  let provider: Provider;

  suiteSetup(async function () {
    this.timeout(ACTIVATION_MS);
    const result = await setupLspTestSuite('tree-tooltip-');
    tmpDir = result.tmpDir;
    provider = getProvider();

    // A project WITH a NuGet package + a project reference so the Dependencies
    // subtree (Packages/Projects) materialises and its non-symbol tooltips run.
    const libDir = path.join(tmpDir, 'TipLib');
    const appDir = path.join(tmpDir, 'TipApp');
    fs.mkdirSync(libDir, { recursive: true });
    fs.mkdirSync(appDir, { recursive: true });
    fs.writeFileSync(
      path.join(libDir, 'TipLib.csproj'),
      '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup>' +
        '<TargetFramework>net9.0</TargetFramework></PropertyGroup></Project>',
    );
    fs.writeFileSync(
      path.join(appDir, 'TipApp.csproj'),
      `<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net9.0</TargetFramework></PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" Version="13.0.3" />
    <ProjectReference Include="../TipLib/TipLib.csproj" />
  </ItemGroup>
</Project>`,
    );
    fs.writeFileSync(
      path.join(appDir, 'Program.cs'),
      'namespace TipApp { public class Program { public void Run() { } } }',
    );

    const slnPath = path.join(tmpDir, 'TipApp.sln');
    fs.writeFileSync(
      slnPath,
      [
        'Microsoft Visual Studio Solution File, Format Version 12.00',
        'Project("{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}") = "TipApp", ' +
          '"TipApp/TipApp.csproj", "{00000000-0000-0000-0000-000000000A01}"',
        'EndProject',
        'Global',
        'EndGlobal',
      ].join('\n'),
    );

    const { uri } = await openCSharpFile(
      appDir,
      'Program.cs',
      'namespace TipApp { public class Program { public void Run() { } } }',
    );
    await pollSymbols(uri, (syms) => syms.length > 0, 30_000);

    await loadUntil(provider, slnPath, 'Newtonsoft.Json', 30_000);
  });

  suiteTeardown(async () => {
    provider.clear();
    await closeAllEditors();
    teardownLspTestSuite(tmpDir);
  });

  teardown(async () => {
    await closeAllEditors();
  });

  test('NuGet package node renders a markdown tooltip with name + version', () => {
    const pkg = requireNodeWhere(
      provider.getChildren(),
      (node) => node.contextValue === 'nugetPackage',
      'a nugetPackage node must exist',
    );

    const tooltip = tooltipOf(app, pkg);
    assert.ok(tooltip instanceof vscode.MarkdownString, 'package tooltip must be a MarkdownString');
    assertContainsAll(
      tooltip.value,
      ['**NuGet Package**', 'Newtonsoft.Json', '13.0.3'],
      'tooltip.value',
    );
  });

  test('symbol and structural nodes get NO non-symbol tooltip (symbols use LSP hover)', () => {
    const roots = requireRoots(provider);

    // Solution, project, and a class are all non-tooltip kinds here.
    const solution = requireAt(roots, 0, 'the solution root');
    assert.strictEqual(
      tooltipOf(app, solution),
      undefined,
      'solution node has no non-symbol tooltip',
    );

    const project = requireNodeWhere(
      roots,
      (node) => node.contextValue === 'project',
      'a project node must exist',
    );
    assert.strictEqual(tooltipOf(app, project), undefined);

    const programClass = requireNodeWhere(
      roots,
      labelledSymbol('Program', 'symbol.class'),
      'Program class node must exist',
    );
    assert.strictEqual(
      tooltipOf(app, programClass),
      undefined,
      'class node has no non-symbol tooltip (handled by hover)',
    );
  });

  test('SYMBOL_CONTEXT_VALUES maps the documented kinds and namespaces every value', () => {
    assert.strictEqual(SYMBOL_CONTEXT_VALUES.Class, 'symbol.class');
    assert.strictEqual(SYMBOL_CONTEXT_VALUES.Interface, 'symbol.interface');
    assert.strictEqual(SYMBOL_CONTEXT_VALUES.Function, 'symbol.delegate');
    assert.strictEqual(SYMBOL_CONTEXT_VALUES.EnumMember, 'symbol.enumMember');
    assert.strictEqual(SYMBOL_CONTEXT_VALUES.Namespace, 'symbol.namespace');
    // Unknown kinds intentionally map to undefined (tree falls back to symbol.unknown).
    assert.strictEqual(SYMBOL_CONTEXT_VALUES.Totally_Made_Up, undefined);
    for (const value of Object.values(SYMBOL_CONTEXT_VALUES)) {
      assert.ok(value.startsWith('symbol.'), `${value} must be namespaced under symbol.`);
    }
  });
});

// ─────────────────────────────────────────────────────────────────
// Suite 3 — state.ts + tree sorting: reactive signals + observable order changes
// ─────────────────────────────────────────────────────────────────

suite('State E2E — reactive sort signals drive tree order', () => {
  const app = testApp();
  let tmpDir: string;
  let provider: Provider;
  let originalSort: SortOrder;

  suiteSetup(async function () {
    this.timeout(ACTIVATION_MS);
    const result = await setupLspTestSuite('tree-sort-');
    tmpDir = result.tmpDir;
    provider = getProvider();
    originalSort = app.sortOrder.value;
    await loadFixtureSolution(provider);
  });

  suiteTeardown(async () => {
    // RESTORE the sort order touched by these flows.
    app.sortOrder.value = originalSort;
    provider.clear();
    await closeAllEditors();
    teardownLspTestSuite(tmpDir);
  });

  teardown(() => {
    app.sortOrder.value = SortOrder.Alphabetical;
  });

  /** Member sortNames under the Calculator class for the current sort order. */
  function calculatorMemberNames(): string[] {
    const calcClass = requireNodeWhere(
      provider.getChildren(),
      labelledSymbol('Calculator', 'symbol.class'),
      'Calculator class must exist',
    );
    return (calcClass.children ?? []).map((child) => child.sortName ?? '');
  }

  test('SORT_CYCLE is a closed 3-ring natural→alphabetical→accessibility→natural', () => {
    assert.strictEqual(SORT_CYCLE[SortOrder.Natural], SortOrder.Alphabetical);
    assert.strictEqual(SORT_CYCLE[SortOrder.Alphabetical], SortOrder.Accessibility);
    assert.strictEqual(SORT_CYCLE[SortOrder.Accessibility], SortOrder.Natural);
  });

  test('cycleSortOrder advances the reactive signal and an effect observes every hop', () => {
    app.sortOrder.value = SortOrder.Natural;
    const observed: SortOrder[] = [];
    const dispose = effect(() => {
      observed.push(app.sortOrder.value);
    });
    try {
      state.cycleSortOrder(app); // → alphabetical
      state.cycleSortOrder(app); // → accessibility
      state.cycleSortOrder(app); // → natural (full ring)
    } finally {
      dispose();
    }
    assert.deepStrictEqual(
      observed,
      [SortOrder.Natural, SortOrder.Alphabetical, SortOrder.Accessibility, SortOrder.Natural],
      'effect re-runs once per signal hop, seeing the full cycle',
    );
    assert.strictEqual(app.sortOrder.value, SortOrder.Natural, 'three hops return to start');
  });

  test('switching to alphabetical sorts Calculator members; natural restores source order', () => {
    app.sortOrder.value = SortOrder.Natural;
    const natural = calculatorMemberNames();
    assert.ok(natural.length >= 2, 'Calculator must expose multiple members');

    app.sortOrder.value = SortOrder.Alphabetical;
    const alphabetical = calculatorMemberNames();
    const expected = [...alphabetical].sort((a, b) => a.localeCompare(b));
    assert.deepStrictEqual(
      alphabetical,
      expected,
      'alphabetical order must be sorted by member name',
    );

    // Natural and alphabetical are the SAME set, just (potentially) reordered.
    assert.deepStrictEqual(
      [...natural].sort((a, b) => a.localeCompare(b)),
      [...alphabetical].sort((a, b) => a.localeCompare(b)),
      'sorting must not add or drop members',
    );

    // The driving signal really changed the tree: switching back to natural and
    // forward to alphabetical is idempotent for the alphabetical projection.
    app.sortOrder.value = SortOrder.Natural;
    app.sortOrder.value = SortOrder.Alphabetical;
    assert.deepStrictEqual(calculatorMemberNames(), alphabetical, 'sort is deterministic');
  });

  // NOTE: these two tests drive and assert the imported `state` module
  // self-consistently. The live provider exported by the extension is bound to a
  // SEPARATELY-bundled state instance (esbuild inlines src into dist), so reading
  // this module after a provider mutation would observe a different instance.
  // Driving state.clear()/loadSolution()/refresh() here covers state.ts's reactive
  // loadSolution/clear/refresh contract directly. This module has no LSP client
  // attached, so symbolsState settles to 'empty' after a load/refresh — that IS
  // the documented contract for a client-less refresh (state.ts:120-127).
  test('clear() and loadSolution() drive solutionPath and symbolsState signals', async () => {
    // Normalize shared state to undefined BEFORE subscribing so the histories
    // capture exactly the two transitions this test drives: load (undefined ->
    // fixture) then clear (fixture -> undefined). clear() on an already-undefined
    // solutionPath is a correct no-op under the signal's Object.is change-detection
    // (signals.ts) and emits nothing — so we must drive a real change to observe
    // the contract. This also makes the test independent of suite execution order.
    state.clear(app);
    const pathHistory: (string | undefined)[] = [];
    const stateHistory: string[] = [];
    const disposePath = app.solutionPath.subscribe((value) => pathHistory.push(value));
    const disposeState = app.symbolsState.subscribe((value) => stateHistory.push(value.kind));
    try {
      await state.loadSolution(app, FIXTURE_SLN);
      assert.strictEqual(
        app.solutionPath.value,
        FIXTURE_SLN,
        'loadSolution sets solutionPath to the fixture solution (deterministic)',
      );
      assert.ok(
        pathHistory.includes(FIXTURE_SLN),
        'the load drove solutionPath through the fixture path',
      );
      // With no LSP client attached, the refresh inside loadSolution settles empty.
      assert.strictEqual(
        app.symbolsState.value.kind,
        'empty',
        'a client-less loadSolution refresh settles symbolsState to empty',
      );

      state.clear(app);
      // clear() drives solutionPath -> undefined and symbolsState -> empty.
      assert.strictEqual(app.solutionPath.value, undefined, 'clear() unsets solutionPath');
      assert.strictEqual(app.symbolsState.value.kind, 'empty', 'clear() empties symbolsState');
      assert.ok(pathHistory.includes(undefined), 'clear() drove solutionPath to undefined');
      assert.ok(stateHistory.includes('empty'), 'clear() drove symbolsState to empty');
    } finally {
      disposePath();
      disposeState();
      state.clear(app);
    }
  });

  test('refresh() re-runs without changing the loaded solution path', async () => {
    await state.loadSolution(app, FIXTURE_SLN);
    assert.strictEqual(app.solutionPath.value, FIXTURE_SLN, 'solution loaded before refresh');

    await state.refresh(app);
    assert.strictEqual(
      app.solutionPath.value,
      FIXTURE_SLN,
      'refresh keeps the same loaded solution path',
    );
    // Client-less refresh keeps symbolsState empty rather than throwing.
    assert.strictEqual(
      app.symbolsState.value.kind,
      'empty',
      'a client-less refresh settles symbolsState to empty',
    );
    state.clear(app);
  });
});

// ─────────────────────────────────────────────────────────────────
// Suite 4 — config.ts: every getter with set/restore round-trips
// ─────────────────────────────────────────────────────────────────

suite('Config E2E — every getter, with workspace round-trips', () => {
  const ws = (): vscode.WorkspaceConfiguration => vscode.workspace.getConfiguration(CONFIG_SECTION);

  /**
   * Set `key`, run `body`, then restore EXACTLY the original workspace value via
   * `inspect(key)?.workspaceValue` (undefined REMOVES the key). Restoring
   * `cfg.get` would bake defaults into the committed fixture settings.json.
   */
  async function withSetting(key: string, value: unknown, body: () => void): Promise<void> {
    const cfg = ws();
    const originalWorkspaceValue = cfg.inspect(key)?.workspaceValue;
    try {
      await cfg.update(key, value, vscode.ConfigurationTarget.Workspace);
      body();
    } finally {
      await cfg.update(key, originalWorkspaceValue, vscode.ConfigurationTarget.Workspace);
    }
  }

  test('string + array + level getters return correct types and reflect overrides', async function () {
    this.timeout(COMMAND_MS);

    // Default-shape assertions (types/contracts) for every getter.
    assert.strictEqual(typeof config.serverPath(), 'string', 'serverPath is a string');
    assert.ok(Array.isArray(config.serverExtraArgs()), 'serverExtraArgs is an array');
    assert.ok(Array.isArray(config.fsiExtraArgs()), 'fsiExtraArgs is an array');
    assert.ok(config.loggingLevel().length > 0, 'loggingLevel is a non-empty string');

    // Round-trip an override and confirm the getter reflects it, then restore.
    // The committed fixture pins NOTHING at workspace scope — a pin there would
    // hide every user-scope write behind it — so restoring "verbatim" means the
    // key is removed again, not parked at a default.
    const committed = ws().inspect('logging.level')?.workspaceValue;
    assert.strictEqual(committed, undefined, 'the fixture workspace pins no logging.level');
    await withSetting('logging.level', 'debug', () => {
      assert.strictEqual(config.loggingLevel(), 'debug', 'loggingLevel reflects the override');
      assert.strictEqual(
        ws().inspect('logging.level')?.workspaceValue,
        'debug',
        'and the override landed at workspace scope',
      );
    });
    assert.strictEqual(
      ws().inspect('logging.level')?.workspaceValue,
      committed,
      'the committed fixture workspace value is restored verbatim',
    );
    assert.strictEqual(
      config.loggingLevel(),
      ws().inspect('logging.level')?.defaultValue,
      'and the getter reads the manifest default again',
    );

    await withSetting('server.extraArgs', ['--verbose', '--port=9091'], () => {
      assert.deepStrictEqual([...config.serverExtraArgs()], ['--verbose', '--port=9091']);
    });

    await withSetting('fsi.extraArgs', ['--use:init.fsx'], () => {
      assert.deepStrictEqual([...config.fsiExtraArgs()], ['--use:init.fsx']);
    });
  });

  test('inlay-hint flags default to true and reflect explicit false overrides', async function () {
    this.timeout(COMMAND_MS);
    assert.ok(config.inlayHintsParameterNames(), 'parameter hints default on');
    assert.ok(config.inlayHintsTypeInference(), 'type-inference hints default on');
    assert.ok(config.inlayHintsPipelineTypes(), 'pipeline hints default on');

    await withSetting('inlayHints.parameterNames', false, () => {
      assert.ok(!config.inlayHintsParameterNames());
    });
    await withSetting('inlayHints.typeInference', false, () => {
      assert.ok(!config.inlayHintsTypeInference());
    });
    await withSetting('inlayHints.pipelineTypes', false, () => {
      assert.ok(!config.inlayHintsPipelineTypes());
    });
  });

  test('nuget + hot-reload booleans default false and reflect a true override', async function () {
    this.timeout(COMMAND_MS);
    assert.ok(!config.nugetIncludePrerelease(), 'prerelease off by default');
    assert.ok(!config.hotReloadOnSave(), 'hot reload on save off by default');

    await withSetting('nuget.includePrerelease', true, () => {
      assert.ok(config.nugetIncludePrerelease());
    });
    await withSetting('hotReload.onSave', true, () => {
      assert.ok(config.hotReloadOnSave());
    });

    // Every boolean getter returns a real boolean primitive.
    for (const value of [
      config.inlayHintsParameterNames(),
      config.inlayHintsTypeInference(),
      config.inlayHintsPipelineTypes(),
      config.nugetIncludePrerelease(),
      config.hotReloadOnSave(),
    ]) {
      assert.strictEqual(typeof value, 'boolean');
    }
  });
});

// ─────────────────────────────────────────────────────────────────
// Suite 5 — solution.ts + result.ts + platform.ts + channel-guard.ts
// ─────────────────────────────────────────────────────────────────

suite('Solution / Result / Platform / Channel E2E', () => {
  let stubs: UiStubs | undefined;

  teardown(async () => {
    stubs?.restore();
    stubs = undefined;
    await closeAllEditors();
  });

  test('toSolutionSelections sorts by (name, path) and findSolutions matches that order', async function () {
    this.timeout(COMMAND_MS);

    // PURE transform: name derived from basename, sorted by name then path.
    const sorted = toSolutionSelections([
      '/repo/Zeta.slnx',
      '/repo/Alpha.sln',
      '/repo/Alpha.slnx',
      '/aaa/Same.sln',
      '/zzz/Same.sln',
    ]);
    assert.deepStrictEqual(
      sorted.map((selection) => selection.name),
      ['Alpha.sln', 'Alpha.slnx', 'Same.sln', 'Same.sln', 'Zeta.slnx'],
      'names sort via localeCompare',
    );
    // Tie on name → path is the ascending tiebreaker.
    const sames = sorted.filter((selection) => selection.name === 'Same.sln');
    assert.deepStrictEqual(
      sames.map((selection) => selection.path),
      ['/aaa/Same.sln', '/zzz/Same.sln'],
      'equal names break ties by path ascending',
    );

    // LIVE discovery against the fixture workspace finds TestFixtures.sln/.slnx,
    // already in canonical order.
    const found = await findSolutions();
    assert.ok(Array.isArray(found), 'findSolutions resolves to an array');
    assert.ok(
      found.some((selection) => selection.name === 'TestFixtures.sln'),
      'fixture .sln must be discovered',
    );
    assert.ok(
      found.some((selection) => selection.name === 'TestFixtures.slnx'),
      'fixture .slnx must be discovered',
    );
    for (const selection of found) {
      assert.strictEqual(
        selection.name,
        path.basename(selection.path),
        'name is exactly the basename',
      );
      assert.ok(
        selection.name.endsWith('.sln') || selection.name.endsWith('.slnx'),
        `unexpected solution extension: ${selection.name}`,
      );
    }
    const reSorted = toSolutionSelections(found.map((selection) => selection.path));
    assert.deepStrictEqual(
      found.map((selection) => selection.path),
      reSorted.map((selection) => selection.path),
      'findSolutions output is already in canonical sort order',
    );
  });

  test('selectSolution command drives the quickPick and loads the chosen solution', async function () {
    this.timeout(LSP_RESPONSE_MS + 5_000);

    const provider = getProvider();
    provider.clear();

    // The fixture workspace has BOTH TestFixtures.sln and .slnx → selectSolution
    // must prompt a quickPick. Use an EXACT-label selector: a substring selector
    // for 'TestFixtures.sln' would also match 'TestFixtures.slnx'.
    stubs = installUiStubs();
    stubs.queuePick((items) =>
      (items as { label?: string }[]).find((item) => item.label === 'TestFixtures.sln'),
    );

    await vscode.commands.executeCommand('sharplsp.selectSolution');

    // The real command path showed exactly one quick pick with both solutions.
    assert.strictEqual(stubs.log.quickPickItems.length, 1, 'selectSolution prompts exactly once');
    const items = stubs.log.quickPickItems[0] as { label: string }[];
    const labels = items.map((item) => item.label);
    assertContainsAll(labels, ['TestFixtures.sln', 'TestFixtures.slnx'], 'quick pick offers the');

    // The command drives the live (bundled) provider, so assert the OBSERVABLE
    // result: a solution root labelled exactly 'TestFixtures.sln' appears in the
    // live tree. (The command sets dist-bundled state, not this module's state.)
    const roots = await pollUntilResult(
      async () => provider.getChildren() ?? [],
      (nodes) =>
        nodes.some(
          (node) => node.contextValue === 'solution' && nodeLabel(node) === 'TestFixtures.sln',
        ),
      LSP_RESPONSE_MS,
      500,
    );
    const slnRoot = roots.find(
      (node) => node.contextValue === 'solution' && nodeLabel(node) === 'TestFixtures.sln',
    );
    assert.ok(
      slnRoot,
      `selected solution must load into the live tree; roots: ${roots
        .map((node) => nodeLabel(node))
        .join(', ')}`,
    );

    provider.clear();
  });

  // ── Loading feedback [SE-LOADING-FEEDBACK] ─────────────────────

  /**
   * BUG: opening a folder left the Solution Explorer blank while the
   * solution list was discovered, and again (after picking a solution) while
   * the solution loaded — the user had no idea anything was happening.
   *
   * The tree MUST show a spinner + message during BOTH phases: while the
   * solution list loads ("Searching for solutions…") and while the selected
   * solution loads ("Loading <name>…"). Transient states are captured by
   * snapshotting the live roots on every tree-change event fired while the
   * real command runs, so the assertions hold however fast the phases pass.
   */
  test('tree shows spinner feedback while discovering and loading a solution', async function () {
    this.timeout(LSP_RESPONSE_MS + 10_000);

    // Self-contained activation: in an isolated run no earlier suite has
    // activated the extension yet (Suite 5 has no suiteSetup by design).
    await sharpLspExtension().activate();

    const provider = getProvider();
    provider.clear();

    // The fixture workspace has BOTH TestFixtures.sln and .slnx → the command
    // prompts a quickPick; answer with the exact .sln label. Two picks are
    // queued: if activation just fired the auto-run, its quickPick consumes
    // the first, and this command's quickPick still gets a real answer.
    stubs = installUiStubs();
    const pickSln = (items: readonly unknown[]): unknown =>
      (items as { label?: string }[]).find((item) => item.label === 'TestFixtures.sln');
    stubs.queuePick(pickSln).queuePick(pickSln);

    const snapshots: TreeNode[][] = [];
    const disposable = provider.onDidChangeTreeData(() => {
      snapshots.push(provider.getChildren() ?? []);
    });

    try {
      await vscode.commands.executeCommand('sharplsp.selectSolution');

      // Final state: the real solution root (not a stuck spinner).
      await pollUntilResult(
        async () => findByContext(provider.getChildren(), 'solution') !== undefined,
        (found) => found,
        LSP_RESPONSE_MS,
        500,
      );
      const finalRoot = findByContext(provider.getChildren(), 'solution');
      assert.ok(finalRoot, 'solution root must exist after the command completes');
      assert.strictEqual(
        nodeLabel(finalRoot),
        'TestFixtures.sln',
        'command must finish with the selected solution loaded',
      );
    } finally {
      disposable.dispose();
      provider.clear();
    }

    const seen = snapshots.map((nodes) => nodes.map(nodeLabel).join(' | '));
    const seenText = seen.join('] / [');

    // a) feedback while the solution LIST loads
    assert.ok(
      seen.some((labels) => labels.includes('Searching for solutions')),
      `tree must show a discovery message while solutions load; saw: [${seenText}]`,
    );
    // b) feedback while the selected SOLUTION loads
    assert.ok(
      seen.some((labels) => labels.includes('Loading TestFixtures.sln')),
      `tree must show a loading message while the solution loads; saw: [${seenText}]`,
    );

    // Both feedback nodes must carry the spinning icon.
    const spinners = snapshots
      .flat()
      .filter(
        (node) =>
          nodeLabel(node).includes('Searching for solutions') ||
          nodeLabel(node).includes('Loading TestFixtures.sln'),
      );
    assert.ok(spinners.length > 0, 'feedback nodes must exist');
    for (const spinner of spinners) {
      assert.strictEqual(
        (spinner.iconPath as { id?: string } | undefined)?.id,
        'loading~spin',
        `feedback node '${nodeLabel(spinner)}' must use the spinning icon`,
      );
    }
  });

  test('openSolution command opens a file dialog when invoked without a path (#621)', async function () {
    this.timeout(COMMAND_MS * 4);
    await sharpLspExtension().activate();
    const provider = getProvider();
    const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    assert.ok(root, 'fixture workspace folder exists');
    const slnxPath = path.join(root, 'TestFixtures.slnx');

    stubs = installUiStubs();
    // Interaction 1 — Command Palette invocation with no argument + cancelled dialog must not throw.
    stubs.queueOpenDialog(undefined);
    await assert.doesNotReject(async () => {
      await vscode.commands.executeCommand('sharplsp.openSolution');
    }, 'openSolution with no args and dismissed dialog must not throw');

    // Interaction 2 — Command Palette invocation + picked .slnx loads that solution.
    stubs.queueOpenDialog([vscode.Uri.file(slnxPath)]);
    await vscode.commands.executeCommand('sharplsp.openSolution');
    await pollUntilResult(
      async () => findByContext(provider.getChildren(), 'solution') !== undefined,
      (found) => found,
      LSP_RESPONSE_MS,
      500,
    );
    const loaded = findByContext(provider.getChildren(), 'solution');
    assert.ok(loaded, 'solution root must appear after picking a solution in openSolution');
    assert.strictEqual(nodeLabel(loaded), 'TestFixtures.slnx');
  });

  test('a findSolutions-backed flow produces and consumes a Result<T,E> via ok()/err()', async function () {
    this.timeout(COMMAND_MS);

    // ok()/err() exercised inside a real flow that wraps live solution discovery.
    async function discover(): Promise<Result<number>> {
      try {
        const found = await findSolutions();
        return ok(found.length);
      } catch (caught) {
        return err(caught instanceof Error ? caught.message : String(caught));
      }
    }

    const result = await discover();
    assert.ok(result.ok, 'discovery must succeed against the fixture workspace');
    if (result.ok) {
      assert.ok(result.value >= 2, 'fixture workspace exposes at least .sln + .slnx');
    }

    // The error arm narrows correctly too.
    const failure: Result<number> = err('boom');
    assert.ok(!failure.ok);
    if (!failure.ok) {
      assert.strictEqual(failure.error, 'boom', 'err() carries its message; discriminant narrows');
    }
  });

  test('detectRuntimePlatform returns a recognised <os>-<arch> triple matching the host', () => {
    const platform = detectRuntimePlatform();
    const valid = new Set([
      'darwin-arm64',
      'darwin-x64',
      'linux-arm64',
      'linux-x64',
      'win32-arm64',
      'win32-x64',
    ]);
    assert.ok(valid.has(platform), `detectRuntimePlatform returned an unknown triple: ${platform}`);
    // It must agree with the actual host process platform prefix.
    assert.ok(
      platform.startsWith(process.platform),
      `triple '${platform}' must start with host platform '${process.platform}'`,
    );
  });

  test('showOutput / showTraceOutput touch the guarded output channels without throwing', async function () {
    this.timeout(COMMAND_MS);
    // These commands call channel.show() through the channel-guard Proxy. Even
    // when the channel races teardown the guard must swallow the error — here we
    // simply assert the registered commands never reject.
    await assertRuns('sharplsp.showOutput');
    await assertRuns('sharplsp.showTraceOutput');
  });
});

// ─────────────────────────────────────────────────────────────────
// Suite 6 — tree.ts findNodeForUri / getParent reveal chain (issue #118)
// ─────────────────────────────────────────────────────────────────

suite('Tree Reveal E2E — active-editor parent chain', () => {
  const app = testApp();
  useFixtureTree(app, 'tree-reveal-');

  test('findNodeForUri resolves a Calculator node and getParent walks up to the solution root', () => {
    const calcUri = vscode.Uri.file(path.join(FIXTURE_DIR, 'Calculator.cs')).toString();
    const live = liveExplorer();

    const node = live.findNodeForUri(calcUri);
    assert.ok(node, 'a tree node living in Calculator.cs must resolve for active-editor sync');
    assert.strictEqual(node.symbolUri, calcUri, 'resolved node belongs to Calculator.cs');

    // Walk getParent() to the top; the chain must terminate at the solution root.
    const chain: TreeNode[] = [];
    let current: TreeNode | undefined = node;
    while (current !== undefined) {
      chain.push(current);
      assert.ok(chain.length < 50, 'parent chain must terminate (no cycle)');
      current = live.getParent(current);
    }
    const top = chain[chain.length - 1];
    assert.ok(top, 'chain has a top');
    assert.strictEqual(
      top.contextValue,
      'solution',
      'reveal chain terminates at the solution root',
    );
    assert.ok(
      chain.some((entry) => entry.contextValue === 'project'),
      'chain passes through the project node so reveal can expand it',
    );

    const roots = live.getChildren();
    assert.ok(roots?.[0]);
    assert.strictEqual(live.getParent(roots[0]), undefined, 'root has no parent');
  });

  test('findNodeForUri returns undefined for a file that contributes no tree symbols', () => {
    const live = liveExplorer();
    const unrelated = vscode.Uri.file(path.join(os.tmpdir(), 'no-such-symbols.cs')).toString();
    assert.strictEqual(
      live.findNodeForUri(unrelated),
      undefined,
      'an unrelated file uri resolves to no tree node',
    );
  });
});
