/**
 * Centralized reactive store and wire types for lazy per-project Solution Explorer
 * symbols (`sharplsp/workspaceSymbols` with `lazy: true` + `sharplsp/projectSymbols`).
 * Implements [SE-WORKSPACE-SYMBOLS-REQUEST], [SE-LOADING-FEEDBACK],
 * [PERF-PROGRESSIVE-LOAD], and [VSCODE-REACTIVITY-STATE].
 */
import { State, type LanguageClient } from 'vscode-languageclient/node';
import * as log from './log.js';
import { directoryOf, isWithin, normalizePath, samePath } from './paths';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

// ── LSP response types ──────────────────────────────────────────

export interface WorkspaceSymbolsResponse {
  readonly projects: ProjectNode[];
  readonly solutionFolders?: SolutionFolderNode[];
}

export interface SolutionFolderNode {
  readonly name: string;
  readonly guid: string;
  readonly parentGuid: string | null;
}

export interface ProjectNode {
  readonly name: string;
  readonly path: string;
  readonly parentFolder?: string | null;
  readonly symbols: FileSymbol[];
}

export interface FileSymbol {
  readonly file: string;
  readonly symbols: SymbolNode[];
}

export interface SymbolNode {
  readonly name: string;
  readonly kind: string;
  readonly detail: string | null;
  readonly access: string | null;
  readonly range: LspRange;
  /** The declared name alone, where a reveal lands. [TEST-GOTO-SOURCE] */
  readonly selectionRange: LspRange;
  readonly children: SymbolNode[];
}

export interface LspRange {
  readonly start: LspPosition;
  readonly end: LspPosition;
}

export interface LspPosition {
  readonly line: number;
  readonly character: number;
}

// ── Lazy per-project symbol state ───────────────────────────────

export type ProjectSymbolsEntry =
  | { readonly kind: 'loading' }
  | { readonly kind: 'loaded'; readonly symbols: readonly FileSymbol[] }
  | { readonly kind: 'error'; readonly message: string };

export interface ProjectSymbolsUpdate {
  /** Normalized project keys updated; `undefined` on full solution reset. */
  readonly projectKeys: readonly string[] | undefined;
}

export interface ProjectRequest {
  readonly token: symbol;
  task?: Promise<void>;
}

/** Schedule a debounced structural refresh (`.sln`/`.slnx`/`.csproj`/`.fsproj` change). */
export function scheduleWorkspaceRefresh(app: App, delayMs: number): void {
  app.pendingStructuralRefresh.value = true;
  armRefreshTimer(app, delayMs);
}

/** Schedule a debounced single-project symbol refresh for an edited source document. */
export function scheduleDocumentRefresh(app: App, filePath: string, delayMs: number): void {
  app.pendingChangedDocuments.peek().add(filePath);
  armRefreshTimer(app, delayMs);
}

/** Consume and reset the pending debounced refresh batch. */
export function takePendingRefresh(app: App): {
  readonly structural: boolean;
  readonly docs: readonly string[];
} {
  const structural = app.pendingStructuralRefresh.peek();
  const docs = [...app.pendingChangedDocuments.peek()];
  app.pendingStructuralRefresh.value = false;
  app.pendingChangedDocuments.peek().clear();
  return { structural, docs };
}

/** Cancel any pending debounced refresh timer and discard queued document paths. */
export function clearRefreshQueue(app: App): void {
  const timer = app.refreshDebounceTimer.peek();
  if (timer !== undefined) {
    clearTimeout(timer);
    app.refreshDebounceTimer.value = undefined;
  }
  app.pendingChangedDocuments.peek().clear();
  app.pendingStructuralRefresh.value = false;
}

function armRefreshTimer(app: App, delayMs: number): void {
  const timer = app.refreshDebounceTimer.peek();
  if (timer !== undefined) clearTimeout(timer);
  app.refreshDebounceTimer.value = setTimeout(() => {
    app.refreshDebounceTimer.value = undefined;
    app.refreshRevision.value = app.refreshRevision.peek() + 1;
  }, delayMs);
}

export interface FetchProjectSymbolsOptions {
  /** Preserve already-loaded symbols while refreshing in the background. */
  readonly keepExisting?: boolean;
}

/** Clear all per-project symbols and invalidate any in-flight replies (e.g. solution switch). */
export function resetProjectSymbols(app: App): void {
  app.projectRequests.value = new Map();
  app.projectSymbols.value = new Map();
  app.projectSymbolsView.value = { projectKeys: undefined };
}

/**
 * Reconcile `projectSymbols` against a new `sharplsp/workspaceSymbols` response:
 * drops removed projects, seeds non-empty inline symbols (non-lazy callers/mocks),
 * and returns previously-loaded lazy project paths that should be re-fetched on refresh.
 */
export function seedProjectSymbols(app: App, projects: readonly ProjectNode[]): readonly string[] {
  const previous = app.projectSymbols.peek();
  const next = new Map<string, ProjectSymbolsEntry>();
  const validKeys = new Set<string>();
  const toRefresh: string[] = [];
  for (const project of projects) {
    const key = normalizePath(project.path);
    validKeys.add(key);
    if (project.symbols.length > 0) {
      next.set(key, { kind: 'loaded', symbols: project.symbols });
      continue;
    }
    const prior = previous.get(key);
    if (prior === undefined || prior.kind === 'error') continue;
    next.set(key, prior);
    if (prior.kind === 'loaded') toRefresh.push(project.path);
  }
  pruneRemovedRequests(app, validKeys);
  app.projectSymbols.value = next;
  return toRefresh;
}

/**
 * True when `projectPath` has not been requested yet AND did not already arrive
 * with inline symbols on `response` (handles non-lazy servers or direct test seeds).
 */
export function needsProjectSymbolsLoad(
  app: App,
  projectPath: string,
  response: WorkspaceSymbolsResponse,
): boolean {
  const key = normalizePath(projectPath);
  if (app.projectSymbols.peek().has(key)) return false;
  const project = response.projects.find((candidate) => samePath(candidate.path, projectPath));
  return project?.symbols.length === 0;
}

/**
 * Fetch symbols for one project via `sharplsp/projectSymbols`, coalescing concurrent
 * expands and dropping late replies if the active solution switched or a newer request ran.
 */
export async function fetchProjectSymbols(
  app: App,
  lsp: LanguageClient | undefined,
  solution: string | undefined,
  activeSolution: () => string | undefined,
  projectPath: string,
  options?: FetchProjectSymbolsOptions,
): Promise<void> {
  if (lsp?.state !== State.Running || solution === undefined) {
    return;
  }
  const key = normalizePath(projectPath);
  const keepExisting = options?.keepExisting === true;
  if (!keepExisting) {
    const existing = app.projectRequests.peek().get(key)?.task;
    if (existing !== undefined) {
      await existing;
      return;
    }
  }
  const token = Symbol();
  const record: ProjectRequest = { token };
  app.projectRequests.peek().set(key, record);
  if (!keepExisting) setProjectEntry(app, key, { kind: 'loading' });
  try {
    const task = runProjectSymbolsRequest(
      app,
      lsp,
      solution,
      activeSolution,
      projectPath,
      key,
      token,
      keepExisting,
    );
    if (app.projectRequests.peek().get(key) === record) record.task = task;
    await task;
  } finally {
    const requests = app.projectRequests.peek();
    if (requests.get(key) === record) requests.delete(key);
  }
}

/**
 * Resolve ONLY the loaded or currently-loading project paths that own any file
 * in `docPaths` (matching loaded symbol files first for linked sources outside
 * project dirs, else deepest enclosing loaded/loading project directory so edits
 * during an initial expand supersede the in-flight request — pi13 #5).
 */
export function owningLoadedProjects(
  app: App,
  docPaths: readonly string[],
  projects: readonly ProjectNode[],
): readonly string[] {
  const loaded = app.projectSymbols.peek();
  const matched = new Set<string>();
  for (const docPath of docPaths) {
    const owner = findLoadedOwnerForDocument(docPath, projects, loaded);
    if (owner !== undefined) matched.add(owner);
  }
  return [...matched];
}

function findLoadedOwnerForDocument(
  docPath: string,
  projects: readonly ProjectNode[],
  loaded: ReadonlyMap<string, ProjectSymbolsEntry>,
): string | undefined {
  for (const project of projects) {
    const entry = loaded.get(normalizePath(project.path));
    if (entry?.kind === 'loaded' && entry.symbols.some((f) => samePath(f.file, docPath))) {
      return project.path;
    }
  }
  let bestPath: string | undefined;
  let bestDirLen = -1;
  for (const project of projects) {
    const kind = loaded.get(normalizePath(project.path))?.kind;
    if (kind !== 'loaded' && kind !== 'loading') continue;
    const projectDir = directoryOf(project.path);
    if (isWithin(docPath, projectDir) && projectDir.length > bestDirLen) {
      bestDirLen = projectDir.length;
      bestPath = project.path;
    }
  }
  return bestPath;
}

/** Re-fetch only the already-loaded projects after a workspace refresh. */
export async function refreshLoadedProjectSymbols(
  app: App,
  lsp: LanguageClient | undefined,
  solution: string | undefined,
  activeSolution: () => string | undefined,
  projectPaths: readonly string[],
): Promise<void> {
  if (projectPaths.length === 0) return;
  await Promise.all(
    projectPaths.map(async (projectPath) => {
      await fetchProjectSymbols(app, lsp, solution, activeSolution, projectPath, {
        keepExisting: true,
      });
    }),
  );
}

// ── Internal helpers ────────────────────────────────────────────

async function runProjectSymbolsRequest(
  app: App,
  lsp: LanguageClient,
  solution: string,
  activeSolution: () => string | undefined,
  projectPath: string,
  key: string,
  token: symbol,
  keepExisting: boolean,
): Promise<void> {
  try {
    const node = await lsp.sendRequest<ProjectNode>('sharplsp/projectSymbols', {
      solution,
      project: projectPath,
    });
    if (!isCurrentRequest(app, solution, activeSolution, key, token)) {
      log.traceInfo(app, `Discarding stale projectSymbols response for ${projectPath}`);
      return;
    }
    setProjectEntry(app, key, { kind: 'loaded', symbols: node.symbols });
  } catch (err: unknown) {
    if (!isCurrentRequest(app, solution, activeSolution, key, token)) return;
    const message = getErrorMessage(err);
    log.info(app, `Failed to load project symbols for ${projectPath}: ${message}`);
    if (!keepExisting || app.projectSymbols.peek().get(key)?.kind !== 'loaded') {
      setProjectEntry(app, key, { kind: 'error', message });
    }
  }
}

function isCurrentRequest(
  app: App,
  solution: string,
  activeSolution: () => string | undefined,
  key: string,
  token: symbol,
): boolean {
  const active = activeSolution();
  return (
    app.projectRequests.peek().get(key)?.token === token &&
    active !== undefined &&
    samePath(active, solution)
  );
}

function setProjectEntry(app: App, key: string, entry: ProjectSymbolsEntry): void {
  app.projectSymbols.peek().set(key, entry);
  app.projectSymbolsView.value = { projectKeys: [key] };
}

function pruneRemovedRequests(app: App, validKeys: ReadonlySet<string>): void {
  const requests = app.projectRequests.peek();
  for (const key of requests.keys()) {
    if (!validKeys.has(key)) requests.delete(key);
  }
}
