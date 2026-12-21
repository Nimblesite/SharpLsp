/**
 * Building the Solution Explorer tree from the server's workspace symbols:
 * solution → projects → dependencies, namespaces and symbols.
 * Implements [SE-TREE], [SE-TREE-NAMESPACE-NEST], [SE-SORT], [SE-CONTEXT-MENUS].
 */
import { Position, Range, ThemeColor, ThemeIcon, TreeItemCollapsibleState, Uri } from 'vscode';
import { CMD_OPEN_SOLUTION } from './constants.js';
import type * as deps from './dependencies.js';
import {
  projectLoadStateFor,
  type ProjectLoadState,
  type SolutionLoadProgress,
} from './load-progress.js';
import { directoryOf, fileNameOf, normalizePath, relativePath, resolvePath } from './paths';
import { proofFilesOf, solutionProofFilesOf } from './proof-files.js';
import { type ProjectSymbolsEntry } from './project-symbols.js';
import { type SolutionSelection, solutionProjects } from './solution.js';
import {
  type FileSymbol,
  type LspRange,
  type ProjectNode,
  type SortOrder,
  type SymbolNode,
  type WorkspaceSymbolsResponse,
} from './state.js';
import { arrangeNamespaces } from './tree-namespaces.js';
import { ExplorerNode, iconForKind, NodeType } from './tree-nodes.js';
import { applySortOrder } from './tree-sort.js';
import { SYMBOL_CONTEXT_VALUES } from './tree-tooltip.js';
import type { App } from './app.js';

export function buildTree(
  app: App,
  solutionPath: string,
  response: WorkspaceSymbolsResponse,
  order: SortOrder,
  nest: boolean,
  progress?: SolutionLoadProgress,
  projectSymbolsMap?: ReadonlyMap<string, ProjectSymbolsEntry>,
): ExplorerNode[] {
  const node = makeSolutionNode(solutionPath);
  const solutionProofs = makeProofFolder(
    solutionProofFilesOf(solutionPath, solutionProjects(app), app.proofFiles.peek()),
    solutionPath,
  );
  const projectNodes = response.projects.map((project) =>
    buildProjectNode(app, project, order, nest, progress, projectSymbolsMap),
  );
  node.children = solutionProofs !== undefined ? [solutionProofs, ...projectNodes] : projectNodes;
  for (const child of node.children) {
    // Wire the child → solution link so TreeView.reveal can walk a complete
    // parent chain from any file node up to the root (issue #118).
    child.parent = node;
  }
  return [node];
}

/**
 * Progressive tree shown when `sharplsp/loadProgress` names projects before
 * `sharplsp/workspaceSymbols` returns, so the explorer shows each project with
 * its own spinner instead of a single solution-wide spinner ([SE-LOADING-FEEDBACK]).
 */
export function buildProgressiveTree(
  solutionPath: string,
  progress: SolutionLoadProgress,
): ExplorerNode[] {
  const node = makeSolutionNode(solutionPath);
  node.children = [...progress.projects.values()].map((project) =>
    buildProgressiveProjectNode(project, node),
  );
  return [node];
}

function makeSolutionNode(solutionPath: string): ExplorerNode {
  const name = fileNameOf(solutionPath);
  const node = new ExplorerNode(name, NodeType.Solution, TreeItemCollapsibleState.Expanded);
  node.iconPath = new ThemeIcon('package', new ThemeColor('terminal.ansiGreen'));
  node.sortName = name;
  node.contextValue = 'solution';
  node.projectFilePath = solutionPath;
  return node;
}

export function buildProgressiveProjectNode(
  project: ProjectLoadState,
  parent: ExplorerNode,
): ExplorerNode {
  const label = `${project.name} (${fileNameOf(project.path)})`;
  const node = new ExplorerNode(label, NodeType.Project, TreeItemCollapsibleState.None);
  node.sortName = project.name;
  node.contextValue = 'project';
  node.projectFilePath = project.path;
  node.parent = parent;
  node.command = {
    title: 'Open Project File',
    command: 'vscode.open',
    arguments: [Uri.file(project.path)],
  };
  applyProjectLoadState(node, project);
  return node;
}

function buildProjectNode(
  app: App,
  project: ProjectNode,
  order: SortOrder,
  nest: boolean,
  progress: SolutionLoadProgress | undefined,
  projectSymbolsMap: ReadonlyMap<string, ProjectSymbolsEntry> | undefined,
): ExplorerNode {
  const file = fileNameOf(project.path);
  const label = `${project.name} (${file})`;
  const node = new ExplorerNode(label, NodeType.Project, TreeItemCollapsibleState.Collapsed);
  node.sortName = project.name;
  node.contextValue = 'project';
  node.projectFilePath = project.path;
  applyProjectLoadState(node, projectLoadStateFor(progress, project.path));
  const entry = resolveProjectSymbolsEntry(project, projectSymbolsMap);
  populateProjectChildren(app, node, project.path, entry, order, nest);
  return node;
}

/**
 * Rebuild only one project node's children for its current lazy symbol state
 * (`undefined` = unloaded collapsed, `'loading'` = `loading~spin` child,
 * `'loaded'` = sorted namespaces/symbols, `'error'` = error row).
 */
export function populateProjectChildren(
  app: App,
  node: ExplorerNode,
  projectPath: string,
  entry: ProjectSymbolsEntry | undefined,
  order: SortOrder,
  nest: boolean,
): void {
  const prefix = [
    buildDependencyFolder(app, projectPath),
    buildProofFolder(app, projectPath),
  ].filter((folder): folder is ExplorerNode => folder !== undefined);
  node.children = buildProjectChildList(prefix, entry, nest);
  node.collapsibleState = projectCollapsibleState(entry, node.children.length);
  if (entry?.kind === 'loaded') sortProjectChildren(node, order);
  // Wire each direct child back to the project so the reveal parent chain is unbroken (issue #118).
  for (const child of node.children) {
    child.parent = node;
  }
}

function resolveProjectSymbolsEntry(
  project: ProjectNode,
  projectSymbolsMap: ReadonlyMap<string, ProjectSymbolsEntry> | undefined,
): ProjectSymbolsEntry | undefined {
  const fromMap = projectSymbolsMap?.get(normalizePath(project.path));
  if (fromMap !== undefined) return fromMap;
  return project.symbols.length > 0 ? { kind: 'loaded', symbols: project.symbols } : undefined;
}

function buildProjectChildList(
  prefix: readonly ExplorerNode[],
  entry: ProjectSymbolsEntry | undefined,
  nest: boolean,
): ExplorerNode[] {
  if (entry === undefined) return [...prefix];
  if (entry.kind === 'loading') return [...prefix, makeFeedbackNode('Loading symbols…')];
  if (entry.kind === 'error') return [...prefix, makeErrorNode(entry.message)];
  return [...prefix, ...groupByNamespace([...entry.symbols], nest)];
}

function projectCollapsibleState(
  entry: ProjectSymbolsEntry | undefined,
  childCount: number,
): TreeItemCollapsibleState {
  if (entry?.kind !== 'loaded') return TreeItemCollapsibleState.Collapsed;
  return childCount > 0 ? TreeItemCollapsibleState.Collapsed : TreeItemCollapsibleState.None;
}

/**
 * Apply live `loadState` icon and description onto a project row. Returns true
 * when the visible icon or description actually changed so callers only fire
 * granular `onDidChangeTreeData(projectNode)` updates ([SE-LOADING-FEEDBACK]).
 */
export function applyProjectLoadState(
  node: ExplorerNode,
  loadState: ProjectLoadState | undefined,
): boolean {
  const prevIcon = node.iconPath instanceof ThemeIcon ? node.iconPath.id : '';
  const prevDesc = typeof node.description === 'string' ? node.description : '';
  const { icon, desc } = projectLoadVisual(loadState);
  if (prevIcon === icon.id && prevDesc === desc) return false;
  node.iconPath = icon;
  node.description = desc;
  return true;
}

function projectLoadVisual(loadState: ProjectLoadState | undefined): {
  icon: ThemeIcon;
  desc: string;
} {
  if (loadState === undefined || loadState.phase === 'loaded' || loadState.phase === 'ready') {
    return { icon: new ThemeIcon('project', new ThemeColor('terminal.ansiCyan')), desc: '' };
  }
  if (loadState.phase === 'failed') {
    return {
      icon: new ThemeIcon('warning', new ThemeColor('list.warningForeground')),
      desc: 'load failed',
    };
  }
  return {
    icon: new ThemeIcon('loading~spin'),
    desc: loadState.phase === 'restoring' ? 'restoring…' : 'loading…',
  };
}

function buildDependencyFolder(app: App, projectPath: string): ExplorerNode | undefined {
  const parsed = app.projectDependencies.peek().get(resolvePath(projectPath));
  if (parsed === undefined) return undefined;
  const hasPackages = parsed.nugetPackages.length > 0;
  const hasProjects = parsed.projectReferences.length > 0;
  if (!hasPackages && !hasProjects) return undefined;

  const folder = new ExplorerNode(
    'Dependencies',
    NodeType.DependencyFolder,
    TreeItemCollapsibleState.Collapsed,
  );
  folder.iconPath = new ThemeIcon('extensions', new ThemeColor('terminal.ansiYellow'));
  folder.sortName = '';
  folder.contextValue = 'dependencyFolder';
  if (hasPackages) {
    folder.children.push(buildPackageFolder(parsed.nugetPackages, projectPath));
  }
  if (hasProjects) {
    folder.children.push(buildProjectRefFolder(parsed.projectReferences, projectPath));
  }
  return folder;
}

function buildPackageFolder(packages: deps.NuGetPackage[], projectPath: string): ExplorerNode {
  const folder = new ExplorerNode(
    'Packages',
    NodeType.DependencyFolder,
    TreeItemCollapsibleState.Collapsed,
  );
  folder.iconPath = new ThemeIcon('package');
  folder.sortName = '0';
  folder.children = packages.map((pkg) => buildNuGetNode(pkg, projectPath));
  return folder;
}

function buildNuGetNode(pkg: deps.NuGetPackage, projectPath: string): ExplorerNode {
  const node = new ExplorerNode(pkg.name, NodeType.NuGetPackage, TreeItemCollapsibleState.None);
  node.description = pkg.version;
  node.iconPath = new ThemeIcon('package', new ThemeColor('terminal.ansiBlue'));
  node.sortName = pkg.name;
  node.contextValue = 'nugetPackage';
  node.projectFilePath = projectPath;
  node.referenceName = pkg.name;
  return node;
}

function buildProjectRefFolder(
  references: deps.ProjectReference[],
  projectPath: string,
): ExplorerNode {
  const folder = new ExplorerNode(
    'Projects',
    NodeType.DependencyFolder,
    TreeItemCollapsibleState.Collapsed,
  );
  folder.iconPath = new ThemeIcon('project', new ThemeColor('terminal.ansiCyan'));
  folder.sortName = '1';
  folder.children = references.map((ref) => buildProjectRefNode(ref, projectPath));
  return folder;
}

function buildProjectRefNode(ref: deps.ProjectReference, projectPath: string): ExplorerNode {
  const node = new ExplorerNode(ref.name, NodeType.ProjectRef, TreeItemCollapsibleState.None);
  node.iconPath = new ThemeIcon('project', new ThemeColor('terminal.ansiCyan'));
  node.sortName = ref.name;
  node.contextValue = 'projectReference';
  node.projectFilePath = projectPath;
  node.referenceName = ref.includePath;
  return node;
}

/** The folders pinned above a project's namespaces, in this order. */
const PINNED_FOLDERS: readonly NodeType[] = [NodeType.DependencyFolder, NodeType.ProofFolder];

/** Keep the Dependencies and Proofs folders pinned at top when sorting. */
function sortProjectChildren(project: ExplorerNode, order: SortOrder): void {
  const pinned = PINNED_FOLDERS.flatMap((type) =>
    project.children.filter((child) => child.nodeType === type),
  );
  const rest = project.children.filter((child) => !PINNED_FOLDERS.includes(child.nodeType));
  applySortOrder(rest, order);
  project.children = [...pinned, ...rest];
}

/**
 * The Proofs folder: the proof files this project owns. Each row carries its
 * `resourceUri`, so the file icon theme and verification badges
 * (`FileDecorationProvider`) paint it like the file itself
 * ([VERIFY-UI-SOLUTION-EXPLORER], [VERIFY-UI-DECORATIONS]).
 */
function buildProofFolder(app: App, projectPath: string): ExplorerNode | undefined {
  const projects = solutionProjects(app);
  const files = proofFilesOf(projectPath, [projectPath, ...projects], app.proofFiles.peek());
  return makeProofFolder(files, projectPath);
}

function makeProofFolder(files: readonly string[], ownerPath: string): ExplorerNode | undefined {
  if (files.length === 0) return undefined;
  const folder = new ExplorerNode(
    'Proofs',
    NodeType.ProofFolder,
    TreeItemCollapsibleState.Collapsed,
  );
  // Neutral: the folder lists proofs, it carries no verdict ([LSP-VERIFY-VERDICT]).
  folder.iconPath = new ThemeIcon('shield');
  folder.sortName = '';
  folder.contextValue = 'proofFolder';
  folder.projectFilePath = ownerPath;
  folder.children = files.map((file) => buildProofFileNode(file, ownerPath, folder));
  return folder;
}

function buildProofFileNode(file: string, projectPath: string, parent: ExplorerNode): ExplorerNode {
  const node = new ExplorerNode(
    fileNameOf(file),
    NodeType.ProofFile,
    TreeItemCollapsibleState.None,
  );
  const uri = Uri.file(file);
  const subfolder = relativePath(directoryOf(projectPath), directoryOf(file));
  node.resourceUri = uri;
  // Indexed like a symbol's file, so opening the proof reveals this row ([SE-ACTIVE-EDITOR-SYNC]).
  node.symbolUri = uri.toString();
  if (subfolder !== '') node.description = subfolder;
  node.sortName = fileNameOf(file);
  node.contextValue = 'proofFile';
  node.projectFilePath = projectPath;
  node.parent = parent;
  node.command = { title: 'Open Proof', command: 'vscode.open', arguments: [uri] };
  return node;
}

function groupByNamespace(fileSymbols: FileSymbol[], nest: boolean): ExplorerNode[] {
  const namespaces = new Map<string, ExplorerNode[]>();
  const noNamespace: ExplorerNode[] = [];

  for (const file of fileSymbols) {
    for (const sym of file.symbols) {
      if (sym.kind === 'Namespace') {
        mergeNamespace(namespaces, sym, file.file);
      } else {
        noNamespace.push(buildSymbolNode(sym, file.file));
      }
    }
  }

  return [...arrangeNamespaces(namespaces, nest, createNamespaceNode), ...noNamespace];
}

/**
 * Merge `sym`'s members into the namespace keyed by its full name. A namespace
 * declared inside another (`namespace A { namespace B {} }`) merges as `A.B`,
 * the same row a `namespace A.B` declaration lands in ([SE-TREE-NAMESPACE-MERGE]).
 */
function mergeNamespace(
  namespaces: Map<string, ExplorerNode[]>,
  sym: SymbolNode,
  filePath: string,
  qualifier = '',
): void {
  const name = `${qualifier}${sym.name}`;
  const isNamespace = (child: SymbolNode): boolean => child.kind === 'Namespace';
  const members = buildSymbolChildren(
    sym.children.filter((child) => !isNamespace(child)),
    filePath,
  );
  namespaces.set(name, [...(namespaces.get(name) ?? []), ...members]);
  for (const inner of sym.children.filter(isNamespace)) {
    mergeNamespace(namespaces, inner, filePath, `${name}.`);
  }
}

function createNamespaceNode(name: string, children: ExplorerNode[]): ExplorerNode {
  const node = new ExplorerNode(name, NodeType.Namespace, TreeItemCollapsibleState.Collapsed);
  node.iconPath = new ThemeIcon(
    'symbol-namespace',
    new ThemeColor('symbolIcon.namespaceForeground'),
  );
  node.sortName = name;
  node.contextValue = 'symbol.namespace';
  node.symbolKind = 'Namespace';
  node.children = children;
  for (const child of children) {
    child.parent = node;
  }
  return node;
}

function buildSymbolNode(sym: SymbolNode, filePath: string): ExplorerNode {
  const label = sym.detail !== null ? `${sym.name} : ${sym.detail}` : sym.name;
  const collapsible =
    sym.children.length > 0 ? TreeItemCollapsibleState.Collapsed : TreeItemCollapsibleState.None;
  const node = new ExplorerNode(label, NodeType.Symbol, collapsible);
  node.iconPath = iconForKind(sym.kind);
  node.sortName = sym.name;
  node.symbolKind = sym.kind;
  node.symbolRange = sym.range;
  node.contextValue = SYMBOL_CONTEXT_VALUES[sym.kind] ?? 'symbol.unknown';
  if (sym.access !== null) node.access = sym.access;
  if (filePath !== '') {
    attachGoToCommand(node, filePath, sym.range);
    node.symbolUri = Uri.file(filePath).toString();
    node.symbolPosition = sym.range.start;
  }
  node.children = buildSymbolChildren(sym.children, filePath);
  for (const child of node.children) {
    child.parent = node;
  }
  return node;
}

function attachGoToCommand(node: ExplorerNode, filePath: string, range: LspRange): void {
  const pos = new Position(range.start.line, range.start.character);
  node.command = {
    title: 'Go to Symbol',
    command: 'vscode.open',
    arguments: [Uri.file(filePath), { selection: new Range(pos, pos) }],
  };
}

function buildSymbolChildren(children: SymbolNode[], filePath: string): ExplorerNode[] {
  return children.map((child) => buildSymbolNode(child, filePath));
}

// ── LSP hover for tree items ─────────────────────────────────────

/** Walk the tree upward to build a fully-qualified name. */
export function buildQualifiedName(node: ExplorerNode): string {
  const parts: string[] = [node.sortName];
  let current = node.parent;
  while (current !== undefined) {
    if (current.nodeType === NodeType.Namespace || current.nodeType === NodeType.Symbol) {
      parts.unshift(current.sortName);
    }
    current = current.parent;
  }
  return parts.join('.');
}

export function buildSolutionChoiceNode(sol: SolutionSelection): ExplorerNode {
  const node = new ExplorerNode(sol.name, NodeType.SolutionChoice, TreeItemCollapsibleState.None);
  node.description = sol.path;
  node.iconPath = new ThemeIcon('file-symlink-directory', new ThemeColor('terminal.ansiGreen'));
  node.contextValue = 'solutionChoice';
  node.command = {
    title: 'Open Solution',
    command: CMD_OPEN_SOLUTION,
    arguments: [sol.path],
  };
  return node;
}

export function makeErrorNode(message: string): ExplorerNode {
  // [HOVER-TREE-IMPLEMENTATION]: an error row has no source position to hover.
  const node = new ExplorerNode(
    `Error: ${message}`,
    NodeType.Feedback,
    TreeItemCollapsibleState.None,
  );
  node.iconPath = new ThemeIcon('error');
  return node;
}

/**
 * Transient node shown while the solution pipeline works — the tree must
 * never just sit blank ([SE-LOADING-FEEDBACK]). `loading~spin` is the same
 * codicon the status bar uses while the LSP is connecting.
 */
export function makeFeedbackNode(message: string): ExplorerNode {
  const node = new ExplorerNode(message, NodeType.Feedback, TreeItemCollapsibleState.None);
  node.iconPath = new ThemeIcon('loading~spin');
  node.contextValue = 'feedback';
  return node;
}
