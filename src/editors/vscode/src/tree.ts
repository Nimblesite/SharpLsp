/** Implements [SE-TREE], [SE-TREE-NAMESPACE-NEST], [SE-SORT], [SE-HOVER], [SE-LOADING-FEEDBACK], and [SE-CONTEXT-MENUS]. */
import {
  isLoadProgressActive,
  progressForSolution,
  projectLoadStateFor,
  type SolutionLoadProgress,
} from './load-progress.js';
import { fileNameOf, normalizePath, samePath } from './paths';
import {
  applyProjectLoadState,
  buildProgressiveTree,
  buildTree,
  buildSolutionChoiceNode,
  makeErrorNode,
  makeFeedbackNode,
} from './tree-build.js';
import { type ExplorerNode, NodeType } from './tree-nodes.js';
import {
  type CancellationToken,
  commands,
  type Disposable,
  type Event,
  EventEmitter,
  type Hover,
  MarkdownString,
  Position,
  type ProviderResult,
  type TreeItem,
  type TreeDataProvider,
  Uri,
} from 'vscode';
import { type LanguageClient } from 'vscode-languageclient/node';
import * as log from './log.js';
import * as projectDeps from './project-deps-store.js';
import { effect } from './signals.js';
import { buildNonSymbolTooltip } from './tree-tooltip.js';
import { type SolutionSelection } from './solution.js';
import * as state from './state.js';

/** Coalescing window for per-project progress bursts on large solutions. */
const PROGRESS_COALESCE_MS = 32;

// ── Tree data provider ───────────────────────────────────────────

export class SolutionExplorerProvider implements TreeDataProvider<ExplorerNode>, Disposable {
  private readonly onDidChangeEmitter = new EventEmitter<ExplorerNode | undefined>();
  public readonly onDidChangeTreeData: Event<ExplorerNode | undefined> =
    this.onDidChangeEmitter.event;

  private roots: ExplorerNode[] = [];
  private projectNodes = new Map<string, ExplorerNode>();
  private progressTimer: ReturnType<typeof setTimeout> | undefined;
  private readonly stopStructure: () => void;
  private readonly stopProgress: () => void;
  private stopSortContext: (() => void) | undefined;
  private disposed = false;

  constructor() {
    // Structural rebuilds run inside `effect()`, which auto-tracks every signal
    // read by `currentRoots()` (and is re-entrancy guarded against batched
    // `projectDeps.ensureAllTracked`). `loadProgress` is peeked in `currentRoots`
    // and subscribed separately below so progress bursts refresh only changed
    // project rows without rebuilding the tree.
    this.stopStructure = effect(() => {
      this.rebuildTree();
    });
    this.stopProgress = state.loadProgress.subscribe((progress) => {
      this.onLoadProgress(progress);
    });
    log.traceInfo('SolutionExplorerProvider: reactive subscriptions active');
  }

  /** Set initial context key for sort order toolbar icon. */
  public initSortContext(): void {
    this.stopSortContext?.();
    void commands.executeCommand('setContext', 'sharplsp.sortOrder', state.sortOrder.value);
    this.stopSortContext = state.sortOrder.subscribe((order) => {
      void commands.executeCommand('setContext', 'sharplsp.sortOrder', order);
    });
  }

  /** Cycle sort order: natural -> alphabetical -> accessibility -> natural. */
  public cycleSortOrder(): void {
    state.cycleSortOrder();
  }

  /** Load a solution and populate the tree. */
  public async loadSolution(solutionPath: string): Promise<void> {
    await state.loadSolution(solutionPath);
  }

  /** Set the LSP client for workspace symbol requests. */
  public setClient(client: LanguageClient): void {
    state.client.value = client;
    log.traceInfo('LSP client attached to state');
  }

  /** Clear the tree. */
  public clear(): void {
    state.clear();
  }

  /** Refresh tree data from the LSP. */
  public async refresh(): Promise<void> {
    await state.refresh();
  }

  /** Show discovered solutions as clickable items via centralized signal state. */
  public showSolutionPicker(solutions: readonly SolutionSelection[]): void {
    state.solutionChoices.value = solutions;
  }

  public getTreeItem(element: ExplorerNode): TreeItem {
    return element;
  }

  public getChildren(element?: ExplorerNode): ProviderResult<ExplorerNode[]> {
    if (element === undefined) return this.roots;
    return element.children;
  }

  /**
   * Parent of a node, required by VS Code for `TreeView.reveal`. The whole
   * chain from any revealable node up to a solution root must resolve, or the
   * active-editor sync silently no-ops (issue #118).
   */
  public getParent(element: ExplorerNode): ProviderResult<ExplorerNode> {
    return element.parent;
  }

  /**
   * First tree node belonging to `uri` (a `file://` document URI), in document
   * order. Used to reveal/select the active editor's file in the tree. Returns
   * `undefined` when the file contributes no symbols. [SE-ACTIVE-EDITOR-SYNC]
   */
  public findNodeForUri(uri: string): ExplorerNode | undefined {
    return findFirstNodeForUri(this.roots, uri);
  }

  /** Resolve tooltip via LSP hover for symbols, instant for non-symbols. */
  public async resolveTreeItem(
    item: TreeItem,
    element: ExplorerNode,
    _token: CancellationToken,
  ): Promise<TreeItem> {
    const lspTooltip = await resolveSymbolTooltip(element);
    item.tooltip = lspTooltip ?? buildNonSymbolTooltip(element);
    return item;
  }

  public dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.clearProgressTimer();
    this.stopStructure();
    this.stopProgress();
    this.stopSortContext?.();
    this.stopSortContext = undefined;
    this.projectNodes.clear();
    this.onDidChangeEmitter.dispose();
  }

  private rebuildTree(): void {
    if (this.disposed) return;
    this.clearProgressTimer();
    this.roots = currentRoots();
    this.projectNodes = indexProjectNodes(this.roots);
    this.onDidChangeEmitter.fire(undefined);
  }

  private onLoadProgress(progress: SolutionLoadProgress | undefined): void {
    if (this.disposed) return;
    const solution = activeSolutionPath();
    const matched = progressForSolution(progress, solution);
    if (!isLoadProgressActive(matched)) {
      this.clearProgressTimer();
      this.flushProgressUpdates(solution, matched);
      return;
    }
    // Render the first progressive projects immediately instead of waiting on the coalesce timer.
    if (this.needsProgressiveRebuild(solution, matched) && this.projectNodes.size === 0) {
      this.rebuildTree();
      return;
    }
    this.scheduleProgressFlush();
  }

  private scheduleProgressFlush(): void {
    if (this.progressTimer !== undefined) return;
    this.progressTimer = setTimeout(() => {
      this.progressTimer = undefined;
      const solution = activeSolutionPath();
      this.flushProgressUpdates(solution, progressForSolution(state.loadProgress.value, solution));
    }, PROGRESS_COALESCE_MS);
  }

  private flushProgressUpdates(
    solution: string | undefined,
    progress: SolutionLoadProgress | undefined,
  ): void {
    if (this.disposed) return;
    if (this.needsProgressiveRebuild(solution, progress)) {
      this.rebuildTree();
      return;
    }
    if (!this.matchesRenderedSolution(solution)) return;
    for (const node of this.projectNodes.values()) {
      if (node.projectFilePath === undefined) continue;
      const loadState = projectLoadStateFor(progress, node.projectFilePath);
      if (applyProjectLoadState(node, loadState)) {
        this.onDidChangeEmitter.fire(node);
      }
    }
  }

  private matchesRenderedSolution(solution: string | undefined): boolean {
    const root = this.roots[0];
    return (
      solution !== undefined &&
      root?.nodeType === NodeType.Solution &&
      root.projectFilePath !== undefined &&
      samePath(root.projectFilePath, solution)
    );
  }

  private needsProgressiveRebuild(
    solution: string | undefined,
    progress: SolutionLoadProgress | undefined,
  ): boolean {
    if (state.symbolsState.value.kind === 'loaded') return false;
    if (solution === undefined || progress === undefined || progress.projects.size === 0) {
      return false;
    }
    if (!this.matchesRenderedSolution(solution)) return true;
    for (const key of progress.projects.keys()) {
      if (!this.projectNodes.has(key)) return true;
    }
    return false;
  }

  private clearProgressTimer(): void {
    if (this.progressTimer === undefined) return;
    clearTimeout(this.progressTimer);
    this.progressTimer = undefined;
  }
}

function activeSolutionPath(): string | undefined {
  const phase = state.loadPhase.value;
  return state.solutionPath.value ?? (phase.kind === 'loading' ? phase.solutionPath : undefined);
}

function indexProjectNodes(roots: readonly ExplorerNode[]): Map<string, ExplorerNode> {
  const map = new Map<string, ExplorerNode>();
  const root = roots[0];
  if (root?.nodeType !== NodeType.Solution) return map;
  for (const child of root.children) {
    if (child.nodeType === NodeType.Project && child.projectFilePath !== undefined) {
      map.set(normalizePath(child.projectFilePath), child);
    }
  }
  return map;
}

/**
 * The tree the shared state currently calls for. [SE-LOADING-FEEDBACK]:
 * once projects are known (from workspaceSymbols or early `sharplsp/loadProgress`
 * events), the tree stays visible and interactive with per-project spinners;
 * a single solution-wide spinner is shown only while discovering solutions or
 * before any projects of the loading solution are known.
 */
function currentRoots(): ExplorerNode[] {
  const phase = state.loadPhase.value;
  if (phase.kind === 'discovering') return [makeFeedbackNode('Searching for solutions…')];
  const symbols = state.symbolsState.value;
  const solution = activeSolutionPath();
  // Peek so progress bursts do not subscribe the structural `effect()`.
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
  return choices.length > 0 ? choices.map((sol) => buildSolutionChoiceNode(sol)) : [];
}

function renderLoadedTree(
  solution: string,
  response: state.WorkspaceSymbolsResponse,
  progress: SolutionLoadProgress | undefined,
): ExplorerNode[] {
  const order = state.sortOrder.value;
  const nest = state.nestNamespaces.value;
  // Track external `.csproj`/`.fsproj` edits reactively through the signal.
  const trackedCount = projectDeps.projectDependencies.value.size;
  log.traceInfo(
    `Rebuilding tree: ${String(response.projects.length)} projects (${String(trackedCount)} tracked), sort=${order}, nest=${String(nest)}`,
  );
  return buildTree(solution, response, order, nest, progress);
}

/** Depth-first search for the first node whose `symbolUri` matches `uri`. */
function findFirstNodeForUri(
  nodes: readonly ExplorerNode[],
  uri: string,
): ExplorerNode | undefined {
  for (const node of nodes) {
    if (node.symbolUri === uri) return node;
    const found = findFirstNodeForUri(node.children, uri);
    if (found !== undefined) return found;
  }
  return undefined;
}

const SYMBOL_NODE_TYPES = new Set<string>([NodeType.Symbol, NodeType.Namespace]);

/** Resolve a tree node's tooltip via the same LSP hover used in the editor. */
async function resolveSymbolTooltip(node: ExplorerNode): Promise<MarkdownString | undefined> {
  if (!SYMBOL_NODE_TYPES.has(node.nodeType)) return undefined;
  if (node.symbolUri === undefined || node.symbolPosition === undefined) {
    return undefined;
  }

  try {
    const uri = Uri.parse(node.symbolUri);
    const pos = new Position(node.symbolPosition.line, node.symbolPosition.character);
    const hovers = await commands.executeCommand<Hover[]>('vscode.executeHoverProvider', uri, pos);
    if (hovers.length === 0) return undefined;

    return hoverToMarkdown(hovers);
  } catch (err) {
    log.traceInfo(`Tree hover failed: ${String(err)}`);
    return undefined;
  }
}

/** Merge all hover contents into a single MarkdownString. */
function hoverToMarkdown(hovers: Hover[]): MarkdownString | undefined {
  const parts: string[] = [];
  for (const hover of hovers) {
    for (const content of hover.contents) {
      if (typeof content === 'string') {
        parts.push(content);
      } else if (content instanceof MarkdownString) {
        parts.push(content.value);
      }
    }
  }
  if (parts.length === 0) return undefined;
  return new MarkdownString(parts.join('\n\n---\n\n'));
}
