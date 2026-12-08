/**
 * Centralized reactive store and wire types for lazy per-project Solution Explorer
 * symbols (`sharplsp/workspaceSymbols` with `lazy: true` + `sharplsp/projectSymbols`).
 * Implements [SE-WORKSPACE-SYMBOLS-REQUEST], [SE-LOADING-FEEDBACK],
 * [PERF-PROGRESSIVE-LOAD], and [VSCODE-REACTIVITY-STATE].
 */
import { State, type LanguageClient } from 'vscode-languageclient/node';
import * as log from './log.js';
import { directoryOf, isWithin, normalizePath, samePath } from './paths';
import { Signal } from './signals.js';
import { getErrorMessage } from './utils.js';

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

/** Per-project lazy symbol cache keyed by normalized project path ([VSCODE-REACTIVITY-STATE]). */
export const projectSymbols = new Signal<ReadonlyMap<string, ProjectSymbolsEntry>>(new Map());

/** Granular change signal so expanding one project rebuilds only that project node. */
export const projectSymbolsView = new Signal<ProjectSymbolsUpdate>({ projectKeys: undefined });

/** Monotonic revision triggered after debounced source or solution/project file changes. */
export const refreshRevision = new Signal<number>(0);

interface ProjectRequest {
  readonly token: symbol;
  readonly task?: Promise<void>;
}

const projectRequests = new Signal<ReadonlyMap<string, ProjectRequest>>(new Map());
const refreshDebounceTimer = new Signal<ReturnType<typeof setTimeout> | undefined>(undefined);
const pendingChangedDocuments = new Signal<Set<string>>(new Set());
const pendingStructuralRefresh = new Signal<boolean>(false);

/** Schedule a debounced structural refresh (`.sln`/`.slnx`/`.csproj`/`.fsproj` change). */
export function scheduleWorkspaceRefresh(delayMs: number): void {
  pendingStructuralRefresh.value = true;
  armRefreshTimer(delayMs);
}

/** Schedule a debounced single-project symbol refresh for an edited source document. */
export function scheduleDocumentRefresh(filePath: string, delayMs: number): void {
  pendingChangedDocuments.peek().add(filePath);
  armRefreshTimer(delayMs);
}

/** Consume and reset the pending debounced refresh batch. */
export function takePendingRefresh(): {
  readonly structural: boolean;
  readonly docs: readonly string[];
} {
  const structural = pendingStructuralRefresh.peek();
  const docs = [...pendingChangedDocuments.peek()];
  pendingStructuralRefresh.value = false;
  pendingChangedDocuments.peek().clear();
  return { structural, docs };
}

/** Cancel any pending debounced refresh timer and discard queued document paths. */
export function clearRefreshQueue(): void {
  const timer = refreshDebounceTimer.peek();
  if (timer !== undefined) {
    clearTimeout(timer);
    refreshDebounceTimer.value = undefined;
  }
  pendingChangedDocuments.peek().clear();
  pendingStructuralRefresh.value = false;
}

function armRefreshTimer(delayMs: number): void {
  const timer = refreshDebounceTimer.peek();
  if (timer !== undefined) clearTimeout(timer);
  refreshDebounceTimer.value = setTimeout(() => {
    refreshDebounceTimer.value = undefined;
    refreshRevision.value = refreshRevision.peek() + 1;
  }, delayMs);
}

export interface FetchProjectSymbolsOptions {
  /** Preserve already-loaded symbols while refreshing in the background. */
  readonly keepExisting?: boolean;
}

/** Clear all per-project symbols and invalidate any in-flight replies (e.g. solution switch). */
export function resetProjectSymbols(): void {
  projectRequests.value = new Map();
  projectSymbols.value = new Map();
  projectSymbolsView.value = { projectKeys: undefined };
}

/**
 * Reconcile `projectSymbols` against a new `sharplsp/workspaceSymbols` response:
 * drops removed projects, seeds non-empty inline symbols (non-lazy callers/mocks),
 * and returns previously-loaded lazy project paths that should be re-fetched on refresh.
 */
export function seedProjectSymbols(projects: readonly ProjectNode[]): readonly string[] {
  const previous = projectSymbols.peek();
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
  pruneRemovedRequests(validKeys);
  projectSymbols.value = next;
  return toRefresh;
}

/**
 * True when `projectPath` has not been requested yet AND did not already arrive
 * with inline symbols on `response` (handles non-lazy servers or direct test seeds).
 */
export function needsProjectSymbolsLoad(
  projectPath: string,
  response: WorkspaceSymbolsResponse,
): boolean {
  const key = normalizePath(projectPath);
  if (projectSymbols.peek().has(key)) return false;
  const project = response.projects.find((candidate) => samePath(candidate.path, projectPath));
  return project?.symbols.length === 0;
}

/**
 * Fetch symbols for one project via `sharplsp/projectSymbols`, coalescing concurrent
 * expands and dropping late replies if the active solution switched or a newer request ran.
 */
export async function fetchProjectSymbols(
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
    const existing = projectRequests.peek().get(key)?.task;
    if (existing !== undefined) {
      await existing;
      return;
    }
  }
  const token = Symbol();
  const next = new Map(projectRequests.peek());
  next.set(key, { token });
  projectRequests.value = next;
  if (!keepExisting) setProjectEntry(key, { kind: 'loading' });
  try {
    const task = runProjectSymbolsRequest(
      lsp,
      solution,
      activeSolution,
      projectPath,
      key,
      token,
      keepExisting,
    );
    updateProjectRequest(key, token, task);
    await task;
  } finally {
    updateProjectRequest(key, token);
  }
}

/**
 * Resolve ONLY the already-loaded project paths that own any file in `docPaths`
 * (matching loaded symbol files first for linked sources outside project dirs,
 * else deepest enclosing project directory). Unloaded projects return nothing.
 */
export function owningLoadedProjects(
  docPaths: readonly string[],
  projects: readonly ProjectNode[],
): readonly string[] {
  const loaded = projectSymbols.peek();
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
    if (loaded.get(normalizePath(project.path))?.kind !== 'loaded') continue;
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
  lsp: LanguageClient | undefined,
  solution: string | undefined,
  activeSolution: () => string | undefined,
  projectPaths: readonly string[],
): Promise<void> {
  if (projectPaths.length === 0) return;
  await Promise.all(
    projectPaths.map(async (projectPath) => {
      await fetchProjectSymbols(lsp, solution, activeSolution, projectPath, { keepExisting: true });
    }),
  );
}

// ── Internal helpers ────────────────────────────────────────────

async function runProjectSymbolsRequest(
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
    if (!isCurrentRequest(solution, activeSolution, key, token)) {
      log.traceInfo(`Discarding stale projectSymbols response for ${projectPath}`);
      return;
    }
    setProjectEntry(key, { kind: 'loaded', symbols: node.symbols });
  } catch (err: unknown) {
    if (!isCurrentRequest(solution, activeSolution, key, token)) return;
    const message = getErrorMessage(err);
    log.info(`Failed to load project symbols for ${projectPath}: ${message}`);
    if (!keepExisting || projectSymbols.peek().get(key)?.kind !== 'loaded') {
      setProjectEntry(key, { kind: 'error', message });
    }
  }
}

function isCurrentRequest(
  solution: string,
  activeSolution: () => string | undefined,
  key: string,
  token: symbol,
): boolean {
  const active = activeSolution();
  return (
    projectRequests.peek().get(key)?.token === token &&
    active !== undefined &&
    samePath(active, solution)
  );
}

function setProjectEntry(key: string, entry: ProjectSymbolsEntry): void {
  const next = new Map(projectSymbols.peek());
  next.set(key, entry);
  projectSymbols.value = next;
  projectSymbolsView.value = { projectKeys: [key] };
}

function pruneRemovedRequests(validKeys: ReadonlySet<string>): void {
  const previous = projectRequests.peek();
  if (previous.size === 0) return;
  const next = new Map<string, ProjectRequest>();
  for (const [key, request] of previous) {
    if (validKeys.has(key)) next.set(key, request);
  }
  if (next.size !== previous.size) projectRequests.value = next;
}

function updateProjectRequest(key: string, token: symbol, task?: Promise<void>): void {
  const current = projectRequests.peek();
  if (current.get(key)?.token !== token) return;
  const next = new Map(current);
  if (task === undefined) next.delete(key);
  else next.set(key, { token, task });
  projectRequests.value = next;
}
