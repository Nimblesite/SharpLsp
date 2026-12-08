/**
 * Centralized reactive derivation for the Solution Explorer tree snapshot and
 * granular invalidations ([VSCODE-REACTIVITY-STATE], [SE-LOADING-FEEDBACK]).
 *
 * `SolutionExplorerProvider` stays a thin stateless VS Code `TreeDataProvider`
 * adapter over `explorerTree` and `explorerInvalidation`.
 */
import {
  commands,
  Disposable,
  type ExtensionContext,
  type TreeView,
  window,
  workspace,
} from 'vscode';
import * as activationState from './activation-state.js';
import { fsharpProjectOfNode } from './add-source-file.js';
import { CONTEXT_FS_PROJECT_SELECTED } from './constants.js';
import {
  progressForSolution,
  projectLoadStateFor,
  type SolutionLoadProgress,
} from './load-progress.js';
import * as log from './log.js';
import {
  directoryOf,
  fileNameOf,
  filePathFromUri,
  isWithin,
  normalizePath,
  samePath,
} from './paths';
import * as projectDeps from './project-deps-store.js';
import { effect, Signal } from './signals.js';
import * as state from './state.js';
import {
  applyProjectLoadState,
  buildProgressiveProjectNode,
  buildProgressiveTree,
  buildSolutionChoiceNode,
  buildTree,
  makeErrorNode,
  makeFeedbackNode,
  populateProjectChildren,
} from './tree-build.js';
import { type ExplorerNode, NodeType } from './tree-nodes.js';
import { getErrorMessage } from './utils.js';

interface ProjectDirEntry {
  readonly key: string;
  readonly path: string;
  readonly dir: string;
}

export interface ExplorerTreeSnapshot {
  readonly roots: readonly ExplorerNode[];
  readonly projectNodes: Map<string, ExplorerNode>;
  readonly uriIndex: Map<string, ExplorerNode>;
  readonly projectDirs: readonly ProjectDirEntry[];
}

export type ExplorerInvalidation =
  { readonly kind: 'all' } | { readonly kind: 'nodes'; readonly nodes: readonly ExplorerNode[] };

/** Single source of truth for the rendered Solution Explorer tree. */
export const explorerTree = new Signal<ExplorerTreeSnapshot>({
  roots: [],
  projectNodes: new Map(),
  uriIndex: new Map(),
  projectDirs: [],
});

/** Latest invalidation emitted whenever `explorerTree` or project load icons change. */
export const explorerInvalidation = new Signal<ExplorerInvalidation>({ kind: 'all' });

/** Bumped ONLY on structural rebuilds or loaded symbol arrivals — never icon-only ticks (pi13 #3). */
const explorerRevealTick = new Signal<number>(0);

const derivationRefCount = new Signal<number>(0);
const derivationDisposer = new Signal<(() => void) | undefined>(undefined);

/**
 * Mount the centralized explorer derivation effects with reference-counted
 * disposal so tests and activation share one derivation and tear it down cleanly.
 */
export function mountExplorerDerivation(): () => void {
  const nextCount = derivationRefCount.peek() + 1;
  derivationRefCount.value = nextCount;
  if (nextCount === 1) {
    const stopStructure = effect(() => {
      rebuildExplorerTree();
    });
    const stopProgress = effect(() => {
      applyProgressUpdate(state.loadProgressView.value);
    });
    const stopProjectSymbols = effect(() => {
      applyProjectSymbolsUpdate(state.projectSymbolsView.value);
    });
    const stopDependencies = projectDeps.projectDependencies.subscribe(refreshChangedDependencies);
    derivationDisposer.value = () => {
      stopStructure();
      stopProgress();
      stopProjectSymbols();
      stopDependencies();
    };
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const remaining = Math.max(0, derivationRefCount.peek() - 1);
    derivationRefCount.value = remaining;
    if (remaining === 0) {
      const stop = derivationDisposer.peek();
      derivationDisposer.value = undefined;
      stop?.();
    }
  };
}

/** A synchronous structural render already includes the new dependency snapshot. */
function refreshChangedDependencies(): void {
  const snapshot = explorerTree.peek();
  queueMicrotask(() => {
    if (
      derivationRefCount.peek() > 0 &&
      state.symbolsState.peek().kind === 'loaded' &&
      explorerTree.peek() === snapshot
    ) {
      rebuildExplorerTree();
    }
  });
}

/** Depth-first search for the first node whose `symbolUri` matches `uri`. */
export function findFirstNodeForUri(
  nodes: readonly ExplorerNode[],
  uri: string,
): ExplorerNode | undefined {
  for (const node of nodes) {
    if (node.symbolUri === uri) return node;
    const match = findFirstNodeForUri(node.children, uri);
    if (match !== undefined) return match;
  }
  return undefined;
}

/**
 * Keep the Solution Explorer in sync with the active editor via centralized
 * Signals ([SE-ACTIVE-EDITOR-SYNC], [VSCODE-REACTIVITY-STATE]).
 */
export function wireActiveEditorReveal(
  context: ExtensionContext,
  treeView: TreeView<ExplorerNode>,
): void {
  const readAutoReveal = (): boolean =>
    workspace.getConfiguration('sharplsp').get<boolean>('solutionExplorer.autoReveal', true);
  activationState.activeEditorUri.value = window.activeTextEditor?.document.uri.toString();
  activationState.explorerVisible.value = treeView.visible;
  activationState.autoRevealEnabled.value = readAutoReveal();
  const stopReveal = effect(() => {
    const uri = activationState.activeEditorUri.value;
    const visible = activationState.explorerVisible.value;
    const enabled = activationState.autoRevealEnabled.value;
    // Subscribe ONLY to structural/symbol reveal ticks — never icon-only progress (pi13 #3).
    const snapshot = activeSnapshot(explorerTree.peek(), explorerRevealTick.value);
    if (uri === undefined || !visible || !enabled) return;
    const node = snapshot.uriIndex.get(uri);
    if (node === undefined) {
      const owner = findOwningUnloadedProject(
        snapshot.projectDirs,
        uri,
        state.projectSymbols.peek(),
      );
      if (owner !== undefined) void state.loadProjectSymbols(owner);
      return;
    }
    void treeView
      .reveal(node, { select: true, focus: false, expand: true })
      .then(undefined, (err: unknown) => {
        log.traceInfo(`Solution Explorer reveal failed: ${getErrorMessage(err)}`);
      });
  });
  context.subscriptions.push(
    new Disposable(stopReveal),
    window.onDidChangeActiveTextEditor((editor) => {
      activationState.activeEditorUri.value = editor?.document.uri.toString();
    }),
    treeView.onDidChangeVisibility((event) => {
      activationState.explorerVisible.value = event.visible;
    }),
    workspace.onDidChangeConfiguration((event) => {
      if (event.affectsConfiguration('sharplsp.solutionExplorer.autoReveal')) {
        activationState.autoRevealEnabled.value = readAutoReveal();
      }
    }),
  );
}

/**
 * Keep `sharplsp.fsProjectSelected` reactively synced from centralized
 * `treeSelection` ([SE-ADD-FILE-COMMAND], [VSCODE-REACTIVITY-STATE]).
 */
export function wireFsProjectContext(
  context: ExtensionContext,
  treeView: TreeView<ExplorerNode>,
): void {
  activationState.treeSelection.value = treeView.selection;
  const stopContext = effect(() => {
    const selected = activationState.treeSelection.value.some(
      (node) => fsharpProjectOfNode(node) !== undefined,
    );
    void commands.executeCommand('setContext', CONTEXT_FS_PROJECT_SELECTED, selected);
  });
  context.subscriptions.push(
    new Disposable(stopContext),
    treeView.onDidChangeSelection((event) => {
      activationState.treeSelection.value = event.selection;
    }),
  );
}

// ── Internal derivation helpers ──────────────────────────────────

function rebuildExplorerTree(): void {
  const roots = currentRoots();
  const projectNodes = indexProjectNodes(roots);
  explorerTree.value = {
    roots,
    projectNodes,
    uriIndex: buildUriIndex(roots),
    projectDirs: buildProjectDirIndex(projectNodes),
  };
  explorerInvalidation.value = { kind: 'all' };
  explorerRevealTick.value = explorerRevealTick.peek() + 1;
}

function activeSnapshot(snapshot: ExplorerTreeSnapshot, _tick: number): ExplorerTreeSnapshot {
  return snapshot;
}

function applyProjectSymbolsUpdate(update: state.ProjectSymbolsUpdate): void {
  if (update.projectKeys === undefined || state.symbolsState.peek().kind !== 'loaded') return;
  const snapshot = explorerTree.peek();
  const symbolsMap = state.projectSymbols.peek();
  const order = state.sortOrder.peek();
  const nest = state.nestNamespaces.peek();
  const changed: ExplorerNode[] = [];
  for (const key of update.projectKeys) {
    const node = snapshot.projectNodes.get(key);
    if (node?.projectFilePath === undefined) continue;
    removeSubtreeUris(node.children, snapshot.uriIndex);
    populateProjectChildren(node, node.projectFilePath, symbolsMap.get(key), order, nest);
    addSubtreeUris(node.children, snapshot.uriIndex);
    changed.push(node);
  }
  if (changed.length > 0) {
    explorerInvalidation.value = { kind: 'nodes', nodes: changed };
    explorerRevealTick.value = explorerRevealTick.peek() + 1;
  }
}

function findOwningUnloadedProject(
  projectDirs: readonly ProjectDirEntry[],
  uri: string,
  symbolsMap: ReadonlyMap<string, state.ProjectSymbolsEntry>,
): string | undefined {
  const symbols = state.symbolsState.peek();
  if (symbols.kind !== 'loaded') return undefined;
  const targetPath = filePathFromUri(uri);
  for (const entry of projectDirs) {
    if (symbolsMap.has(entry.key)) continue;
    if (isWithin(targetPath, entry.dir)) return entry.path;
  }
  return undefined;
}

function applyProgressUpdate(update: state.LoadProgressViewUpdate): void {
  const solution = activeSolutionPath(state.solutionPath.peek(), state.loadPhase.peek());
  const matched = progressForSolution(update.progress, solution);
  const snapshot = explorerTree.peek();
  if (needsInitialProgressiveTree(solution, matched, snapshot)) {
    rebuildExplorerTree();
    return;
  }
  if (!matchesRenderedSolution(snapshot.roots, solution)) return;
  const appended = appendMissingProgressiveProjects(snapshot, matched);
  const changed = updateProjectLoadIcons(snapshot.projectNodes, matched, update.dirtyProjects);
  if (appended) {
    const root = snapshot.roots[0];
    if (root !== undefined) explorerInvalidation.value = { kind: 'nodes', nodes: [root] };
    return;
  }
  if (changed.length > 0) {
    explorerInvalidation.value = { kind: 'nodes', nodes: changed };
  }
}

function appendMissingProgressiveProjects(
  snapshot: ExplorerTreeSnapshot,
  progress: SolutionLoadProgress | undefined,
): boolean {
  if (state.symbolsState.peek().kind === 'loaded' || progress === undefined) return false;
  const root = snapshot.roots[0];
  if (root === undefined) return false;
  let appended = false;
  for (const [key, project] of progress.projects) {
    if (snapshot.projectNodes.has(key)) continue;
    const node = buildProgressiveProjectNode(project, root);
    root.children.push(node);
    snapshot.projectNodes.set(key, node);
    appended = true;
  }
  return appended;
}

function updateProjectLoadIcons(
  projectNodes: ReadonlyMap<string, ExplorerNode>,
  progress: SolutionLoadProgress | undefined,
  dirtyProjects: readonly string[] | undefined,
): ExplorerNode[] {
  const changed: ExplorerNode[] = [];
  const targets =
    dirtyProjects !== undefined
      ? resolveDirtyNodes(projectNodes, dirtyProjects)
      : projectNodes.values();
  for (const node of targets) {
    if (node.projectFilePath === undefined) continue;
    if (applyProjectLoadState(node, projectLoadStateFor(progress, node.projectFilePath))) {
      changed.push(node);
    }
  }
  return changed;
}

function resolveDirtyNodes(
  projectNodes: ReadonlyMap<string, ExplorerNode>,
  dirtyProjects: readonly string[],
): ExplorerNode[] {
  const nodes: ExplorerNode[] = [];
  for (const key of dirtyProjects) {
    const node = projectNodes.get(key);
    if (node !== undefined) nodes.push(node);
  }
  return nodes;
}

function activeSolutionPath(
  solution: string | undefined,
  phase: state.LoadPhase,
): string | undefined {
  return solution ?? (phase.kind === 'loading' ? phase.solutionPath : undefined);
}

function indexProjectNodes(roots: readonly ExplorerNode[]): Map<string, ExplorerNode> {
  const map = new Map<string, ExplorerNode>();
  const walk = (nodes: readonly ExplorerNode[]): void => {
    for (const node of nodes) {
      if (node.nodeType === NodeType.Project && node.projectFilePath !== undefined) {
        map.set(normalizePath(node.projectFilePath), node);
      }
      walk(node.children);
    }
  };
  walk(roots);
  return map;
}

function matchesRenderedSolution(
  roots: readonly ExplorerNode[],
  solution: string | undefined,
): boolean {
  const root = roots[0];
  return (
    solution !== undefined &&
    root?.nodeType === NodeType.Solution &&
    root.projectFilePath !== undefined &&
    samePath(root.projectFilePath, solution)
  );
}

function buildUriIndex(roots: readonly ExplorerNode[]): Map<string, ExplorerNode> {
  const index = new Map<string, ExplorerNode>();
  addSubtreeUris(roots, index);
  return index;
}

function addSubtreeUris(nodes: readonly ExplorerNode[], index: Map<string, ExplorerNode>): void {
  for (const node of nodes) {
    if (node.symbolUri !== undefined && !index.has(node.symbolUri)) index.set(node.symbolUri, node);
    addSubtreeUris(node.children, index);
  }
}

function removeSubtreeUris(nodes: readonly ExplorerNode[], index: Map<string, ExplorerNode>): void {
  for (const node of nodes) {
    if (node.symbolUri !== undefined && index.get(node.symbolUri) === node) {
      index.delete(node.symbolUri);
    }
    removeSubtreeUris(node.children, index);
  }
}

function buildProjectDirIndex(
  projectNodes: ReadonlyMap<string, ExplorerNode>,
): readonly ProjectDirEntry[] {
  const entries: ProjectDirEntry[] = [];
  for (const [key, node] of projectNodes) {
    if (node.projectFilePath === undefined) continue;
    entries.push({ key, path: node.projectFilePath, dir: directoryOf(node.projectFilePath) });
  }
  return entries.sort((a, b) => b.dir.length - a.dir.length);
}

function needsInitialProgressiveTree(
  solution: string | undefined,
  progress: SolutionLoadProgress | undefined,
  snapshot: ExplorerTreeSnapshot,
): boolean {
  if (state.symbolsState.peek().kind === 'loaded') return false;
  if (solution === undefined || progress === undefined || progress.projects.size === 0) {
    return false;
  }
  return !matchesRenderedSolution(snapshot.roots, solution);
}

function currentRoots(): ExplorerNode[] {
  const phase = state.loadPhase.value;
  if (phase.kind === 'discovering') return [makeFeedbackNode('Searching for solutions…')];
  const symbols = state.symbolsState.value;
  const solution = activeSolutionPath(state.solutionPath.value, phase);
  const progress = progressForSolution(state.loadProgress.peek(), solution);
  if (symbols.kind === 'loaded' && solution !== undefined) {
    return renderLoadedTree(solution, symbols.response, progress);
  }
  if (solution !== undefined && progress !== undefined && progress.projects.size > 0) {
    return buildProgressiveTree(solution, progress);
  }
  if (phase.kind === 'loading') {
    return [makeFeedbackNode(`Loading ${fileNameOf(phase.solutionPath)}…`)];
  }
  if (symbols.kind === 'error') return [makeErrorNode(symbols.message)];
  const choices = state.solutionChoices.value;
  return choices.length > 0 ? choices.map(buildSolutionChoiceNode) : [];
}

function renderLoadedTree(
  solution: string,
  response: state.WorkspaceSymbolsResponse,
  progress: SolutionLoadProgress | undefined,
): ExplorerNode[] {
  const order = state.sortOrder.value;
  const nest = state.nestNamespaces.value;
  const trackedCount = projectDeps.projectDependencies.peek().size;
  log.traceInfo(
    `Rebuilding tree: ${String(response.projects.length)} projects (${String(trackedCount)} tracked), sort=${order}, nest=${String(nest)}`,
  );
  return buildTree(solution, response, order, nest, progress, state.projectSymbols.peek());
}
