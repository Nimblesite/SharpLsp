/**
 * Thin VS Code `TreeDataProvider` adapter over centralized explorer Signals
 * ([SE-TREE], [SE-TREE-NAMESPACE-NEST], [SE-SORT], [SE-HOVER],
 * [SE-LOADING-FEEDBACK], [SE-CONTEXT-MENUS], [VSCODE-REACTIVITY-STATE]).
 */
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
  type TreeDataProvider,
  type TreeItem,
  Uri,
} from 'vscode';
import { type LanguageClient } from 'vscode-languageclient/node';
import { findFirstNodeForUri, mountExplorerDerivation } from './explorer-state.js';
import * as log from './log.js';
import { effect } from './signals.js';
import { type SolutionSelection } from './solution.js';
import * as state from './state.js';
import { type ExplorerNode, NodeType } from './tree-nodes.js';
import { buildNonSymbolTooltip } from './tree-tooltip.js';
import type { App } from './app.js';

export class SolutionExplorerProvider implements TreeDataProvider<ExplorerNode>, Disposable {
  private readonly onDidChangeEmitter = new EventEmitter<ExplorerNode | undefined>();
  public readonly onDidChangeTreeData: Event<ExplorerNode | undefined> =
    this.onDidChangeEmitter.event;

  private readonly stopDerivation: () => void;
  private readonly stopUpdates: readonly (() => void)[];
  private stopSortContext: (() => void) | undefined;
  private disposed = false;

  constructor(private readonly app: App) {
    this.stopDerivation = mountExplorerDerivation(app);
    const repaint = (rows: readonly (ExplorerNode | undefined)[]): void => {
      if (this.disposed) return;
      for (const row of rows) this.onDidChangeEmitter.fire(row);
    };
    this.stopUpdates = [
      app.explorerTree.subscribe(() => {
        repaint([undefined]);
      }),
      app.explorerProgressRows.subscribe(repaint),
      app.explorerSymbolRows.subscribe(repaint),
    ];
    log.traceInfo(app, 'SolutionExplorerProvider: reactive adapter active');
  }

  /** Keep the sort order toolbar context key reactively synced to `state.sortOrder`. */
  public initSortContext(): void {
    this.stopSortContext?.();
    this.stopSortContext = effect(() => {
      void commands.executeCommand('setContext', 'sharplsp.sortOrder', this.app.sortOrder.value);
    });
  }

  /** Cycle sort order: natural -> alphabetical -> accessibility -> natural. */
  public cycleSortOrder(): void {
    state.cycleSortOrder(this.app);
  }

  /** Load a solution and populate the tree. */
  public async loadSolution(solutionPath: string): Promise<void> {
    await state.loadSolution(this.app, solutionPath);
  }

  /** Set the LSP client for workspace symbol requests. */
  public setClient(client: LanguageClient): void {
    this.app.client.value = client;
    log.traceInfo(this.app, 'LSP client attached to state');
  }

  /** Clear the tree. */
  public clear(): void {
    state.clear(this.app);
  }

  /** Refresh tree data from the LSP. */
  public async refresh(): Promise<void> {
    await state.refresh(this.app);
  }

  /** Show discovered solutions as clickable items via centralized signal state. */
  public showSolutionPicker(solutions: readonly SolutionSelection[]): void {
    this.app.solutionChoices.value = solutions;
  }

  public getTreeItem(element: ExplorerNode): TreeItem {
    return element;
  }

  public getChildren(element?: ExplorerNode): ProviderResult<ExplorerNode[]> {
    if (element === undefined) return [...this.app.explorerTree.peek().roots];
    const symbols = this.app.symbolsState.peek();
    if (
      element.nodeType === NodeType.Project &&
      element.projectFilePath !== undefined &&
      symbols.kind === 'loaded' &&
      state.needsProjectSymbolsLoad(this.app, element.projectFilePath, symbols.response)
    ) {
      void state.loadProjectSymbols(this.app, element.projectFilePath);
    }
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
    return findFirstNodeForUri(this.app.explorerTree.peek().roots, uri);
  }

  /** Resolve tooltip via LSP hover for symbols, instant for non-symbols. */
  public async resolveTreeItem(
    item: TreeItem,
    element: ExplorerNode,
    _token: CancellationToken,
  ): Promise<TreeItem> {
    const lspTooltip = await resolveSymbolTooltip(this.app, element);
    item.tooltip = lspTooltip ?? buildNonSymbolTooltip(this.app, element);
    return item;
  }

  public dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    for (const stop of this.stopUpdates) stop();
    this.stopDerivation();
    this.stopSortContext?.();
    this.stopSortContext = undefined;
    this.onDidChangeEmitter.dispose();
  }
}

const SYMBOL_NODE_TYPES: ReadonlySet<string> = new Set([NodeType.Symbol, NodeType.Namespace]);

/** Resolve a tree node's tooltip via the same LSP hover used in the editor. */
async function resolveSymbolTooltip(
  app: App,
  node: ExplorerNode,
): Promise<MarkdownString | undefined> {
  if (!SYMBOL_NODE_TYPES.has(node.nodeType)) return undefined;
  if (node.symbolUri === undefined || node.symbolPosition === undefined) return undefined;

  try {
    const uri = Uri.parse(node.symbolUri);
    const pos = new Position(node.symbolPosition.line, node.symbolPosition.character);
    const hovers = await commands.executeCommand<Hover[]>('vscode.executeHoverProvider', uri, pos);
    return hovers.length === 0 ? undefined : hoverToMarkdown(hovers);
  } catch (err) {
    log.traceInfo(app, `Tree hover failed: ${String(err)}`);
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
  return parts.length > 0 ? new MarkdownString(parts.join('\n\n')) : undefined;
}
