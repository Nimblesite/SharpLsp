/**
 * Centralized reactive derivation for the Solution Explorer tree snapshot and
 * granular invalidations ([VSCODE-REACTIVITY-STATE], [SE-LOADING-FEEDBACK]).
 *
 * `SolutionExplorerProvider` stays a thin stateless VS Code `TreeDataProvider`
 * adapter over `explorerTree`, `explorerProgressRows` and `explorerSymbolRows`.
 *
 * A signal holds one value, so two derivations writing one signal in one batch lose
 * the first write. Each repaint source therefore has ONE writer, and each derivation
 * reruns for its own input alone (#743).
 */
import {
  commands,
  Disposable,
  type ExtensionContext,
  type TreeView,
  window,
  workspace,
} from 'vscode';
import { fsharpProjectOfNode } from './add-source-file.js';
import { CONTEXT_FS_PROJECT_SELECTED } from './constants.js';
import type { ProjectDependencies } from './dependencies.js';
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
import { effect, untracked } from './signals.js';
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
import type { App } from './app.js';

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
  /** The dependency map the project nodes were built from. */
  readonly dependencies: ReadonlyMap<string, ProjectDependencies>;
  /** The proof files the Proofs folders were built from ([VERIFY-UI-SOLUTION-EXPLORER]). */
  readonly proofFiles: readonly string[];
}

/**
 * Mount the centralized explorer derivation effects with reference-counted
 * disposal so tests and activation share one derivation and tear it down cleanly.
 */
export function mountExplorerDerivation(app: App): () => void {
  const nextCount = app.derivationRefCount.peek() + 1;
  app.derivationRefCount.value = nextCount;
  if (nextCount === 1) {
    const stopStructure = effect(() => {
      rebuildExplorerTree(app);
    });
    const stopProgress = effect(() => {
      const update = app.loadProgressView.value;
      untracked(() => {
        applyProgressUpdate(app, update);
      });
    });
    const stopProjectSymbols = effect(() => {
      const update = app.projectSymbolsView.value;
      untracked(() => {
        applyProjectSymbolsUpdate(app, update);
      });
    });
    const stopDependencies = app.projectDependencies.subscribe(() => {
      refreshChangedDependencies(app);
    });
    const stopProofFiles = app.proofFiles.subscribe(() => {
      refreshChangedDependencies(app);
    });
    app.derivationDisposer.value = () => {
      stopStructure();
      stopProgress();
      stopProjectSymbols();
      stopDependencies();
      stopProofFiles();
    };
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const remaining = Math.max(0, app.derivationRefCount.peek() - 1);
    app.derivationRefCount.value = remaining;
    if (remaining === 0) {
      const stop = app.derivationDisposer.peek();
      app.derivationDisposer.value = undefined;
      stop?.();
    }
  };
}

/**
 * Rebuild once per turn, unless a structural render already drew the newest
 * dependencies and proof files.
 */
function refreshChangedDependencies(app: App): void {
  queueMicrotask(() => {
    const drawn = app.explorerTree.peek();
    if (
      app.derivationRefCount.peek() > 0 &&
      app.symbolsState.peek().kind === 'loaded' &&
      (drawn.dependencies !== app.projectDependencies.peek() ||
        drawn.proofFiles !== app.proofFiles.peek())
    ) {
      rebuildExplorerTree(app);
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
  app: App,
  context: ExtensionContext,
  treeView: TreeView<ExplorerNode>,
): void {
  const readAutoReveal = (): boolean =>
    workspace.getConfiguration('sharplsp').get<boolean>('solutionExplorer.autoReveal', true);
  app.activeEditorUri.value = window.activeTextEditor?.document.uri.toString();
  app.explorerVisible.value = treeView.visible;
  app.autoRevealEnabled.value = readAutoReveal();
  const stopReveal = effect(() => {
    const uri = app.activeEditorUri.value;
    const visible = app.explorerVisible.value;
    const enabled = app.autoRevealEnabled.value;
    // Subscribe ONLY to structural/symbol reveal ticks — never icon-only progress (pi13 #3).
    const snapshot = activeSnapshot(app.explorerTree.peek(), app.explorerRevealTick.value);
    if (uri === undefined || !visible || !enabled) return;
    const node = snapshot.uriIndex.get(uri);
    if (node === undefined) {
      const owner = findOwningUnloadedProject(
        app,
        snapshot.projectDirs,
        uri,
        app.projectSymbols.peek(),
      );
      if (owner !== undefined) void state.loadProjectSymbols(app, owner);
      return;
    }
    void treeView
      .reveal(node, { select: true, focus: false, expand: true })
      .then(undefined, (err: unknown) => {
        log.traceInfo(app, `Solution Explorer reveal failed: ${getErrorMessage(err)}`);
      });
  });
  context.subscriptions.push(
    new Disposable(stopReveal),
    window.onDidChangeActiveTextEditor((editor) => {
      app.activeEditorUri.value = editor?.document.uri.toString();
    }),
    treeView.onDidChangeVisibility((event) => {
      app.explorerVisible.value = event.visible;
    }),
    workspace.onDidChangeConfiguration((event) => {
      if (event.affectsConfiguration('sharplsp.solutionExplorer.autoReveal')) {
        app.autoRevealEnabled.value = readAutoReveal();
      }
    }),
  );
}

/**
 * Keep `sharplsp.fsProjectSelected` reactively synced from centralized
 * `treeSelection` ([SE-ADD-FILE-COMMAND], [VSCODE-REACTIVITY-STATE]).
 */
export function wireFsProjectContext(
  app: App,
  context: ExtensionContext,
  treeView: TreeView<ExplorerNode>,
): void {
  app.treeSelection.value = treeView.selection;
  const stopContext = effect(() => {
    const selected = app.treeSelection.value.some(
      (node) => fsharpProjectOfNode(node) !== undefined,
    );
    void commands.executeCommand('setContext', CONTEXT_FS_PROJECT_SELECTED, selected);
  });
  context.subscriptions.push(
    new Disposable(stopContext),
    treeView.onDidChangeSelection((event) => {
      app.treeSelection.value = event.selection;
    }),
  );
}

// ── Internal derivation helpers ──────────────────────────────────

function rebuildExplorerTree(app: App): void {
  const dependencies = app.projectDependencies.peek();
  const proofFiles = app.proofFiles.peek();
  const roots = currentRoots(app);
  const projectNodes = indexProjectNodes(roots);
  app.explorerTree.value = {
    roots,
    projectNodes,
    uriIndex: buildUriIndex(roots),
    projectDirs: buildProjectDirIndex(projectNodes),
    dependencies,
    proofFiles,
  };
  app.explorerRevealTick.value = app.explorerRevealTick.peek() + 1;
}

function activeSnapshot(snapshot: ExplorerTreeSnapshot, _tick: number): ExplorerTreeSnapshot {
  return snapshot;
}

function applyProjectSymbolsUpdate(app: App, update: state.ProjectSymbolsUpdate): void {
  if (update.projectKeys === undefined || app.symbolsState.peek().kind !== 'loaded') return;
  const snapshot = app.explorerTree.peek();
  const symbolsMap = app.projectSymbols.peek();
  const order = app.sortOrder.peek();
  const nest = app.nestNamespaces.peek();
  const changed: ExplorerNode[] = [];
  for (const key of update.projectKeys) {
    const node = snapshot.projectNodes.get(key);
    if (node?.projectFilePath === undefined) continue;
    removeSubtreeUris(node.children, snapshot.uriIndex);
    populateProjectChildren(app, node, node.projectFilePath, symbolsMap.get(key), order, nest);
    addSubtreeUris(node.children, snapshot.uriIndex);
    changed.push(node);
  }
  if (changed.length > 0) {
    app.explorerSymbolRows.value = changed;
    app.explorerRevealTick.value = app.explorerRevealTick.peek() + 1;
  }
}

function findOwningUnloadedProject(
  app: App,
  projectDirs: readonly ProjectDirEntry[],
  uri: string,
  symbolsMap: ReadonlyMap<string, state.ProjectSymbolsEntry>,
): string | undefined {
  const symbols = app.symbolsState.peek();
  if (symbols.kind !== 'loaded') return undefined;
  const targetPath = filePathFromUri(uri);
  for (const entry of projectDirs) {
    if (symbolsMap.has(entry.key)) continue;
    if (isWithin(targetPath, entry.dir)) return entry.path;
  }
  return undefined;
}

function applyProgressUpdate(app: App, update: state.LoadProgressViewUpdate): void {
  const solution = activeSolutionPath(app.solutionPath.peek(), app.loadPhase.peek());
  const matched = progressForSolution(update.progress, solution);
  const snapshot = app.explorerTree.peek();
  if (needsInitialProgressiveTree(app, solution, matched, snapshot)) {
    rebuildExplorerTree(app);
    return;
  }
  if (!matchesRenderedSolution(snapshot.roots, solution)) return;
  const appended = appendMissingProgressiveProjects(app, snapshot, matched);
  const changed = updateProjectLoadIcons(snapshot.projectNodes, matched, update.dirtyProjects);
  if (appended) {
    const root = snapshot.roots[0];
    if (root !== undefined) app.explorerProgressRows.value = [root];
    return;
  }
  if (changed.length > 0) {
    app.explorerProgressRows.value = changed;
  }
}

function appendMissingProgressiveProjects(
  app: App,
  snapshot: ExplorerTreeSnapshot,
  progress: SolutionLoadProgress | undefined,
): boolean {
  if (app.symbolsState.peek().kind === 'loaded' || progress === undefined) return false;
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
  app: App,
  solution: string | undefined,
  progress: SolutionLoadProgress | undefined,
  snapshot: ExplorerTreeSnapshot,
): boolean {
  if (app.symbolsState.peek().kind === 'loaded') return false;
  if (solution === undefined || progress === undefined || progress.projects.size === 0) {
    return false;
  }
  return !matchesRenderedSolution(snapshot.roots, solution);
}

function currentRoots(app: App): ExplorerNode[] {
  const phase = app.loadPhase.value;
  if (phase.kind === 'discovering') return [makeFeedbackNode('Searching for solutions…')];
  const symbols = app.symbolsState.value;
  const solution = activeSolutionPath(app.solutionPath.value, phase);
  const progress = progressForSolution(app.loadProgress.peek(), solution);
  if (symbols.kind === 'loaded' && solution !== undefined) {
    return renderLoadedTree(app, solution, symbols.response, progress);
  }
  if (solution !== undefined && progress !== undefined && progress.projects.size > 0) {
    return buildProgressiveTree(solution, progress);
  }
  if (phase.kind === 'loading') {
    return [makeFeedbackNode(`Loading ${fileNameOf(phase.solutionPath)}…`)];
  }
  if (symbols.kind === 'error') return [makeErrorNode(symbols.message)];
  const choices = app.solutionChoices.value;
  return choices.length > 0 ? choices.map(buildSolutionChoiceNode) : [];
}

function renderLoadedTree(
  app: App,
  solution: string,
  response: state.WorkspaceSymbolsResponse,
  progress: SolutionLoadProgress | undefined,
): ExplorerNode[] {
  const order = app.sortOrder.value;
  const nest = app.nestNamespaces.value;
  const trackedCount = app.projectDependencies.peek().size;
  log.traceInfo(
    app,
    `Rebuilding tree: ${String(response.projects.length)} projects (${String(trackedCount)} tracked), sort=${order}, nest=${String(nest)}`,
  );
  return buildTree(app, solution, response, order, nest, progress, app.projectSymbols.peek());
}
