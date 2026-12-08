import { State, type LanguageClient } from 'vscode-languageclient/node';
import {
  applyLoadProgress,
  isLoadProgressActive,
  languagesInProjects,
  type LoadPhase,
  type LoadProgressLanguage,
  type LoadProgressNotification,
  type SolutionLoadProgress,
} from './load-progress.js';
import { normalizePath, samePath } from './paths';
import { setTrackedProjects } from './project-deps-store.js';
import {
  clearRefreshQueue,
  fetchProjectSymbols,
  owningLoadedProjects,
  refreshLoadedProjectSymbols,
  resetProjectSymbols,
  seedProjectSymbols,
  takePendingRefresh,
  type WorkspaceSymbolsResponse,
} from './project-symbols.js';
import { Signal } from './signals.js';
import { type SolutionSelection } from './solution.js';
import * as log from './log.js';
import { getErrorMessage } from './utils.js';

export type { LoadPhase, LoadProgressNotification, SolutionLoadProgress };
export type {
  FileSymbol,
  LspPosition,
  LspRange,
  ProjectNode,
  ProjectSymbolsEntry,
  ProjectSymbolsUpdate,
  SolutionFolderNode,
  SymbolNode,
  WorkspaceSymbolsResponse,
} from './project-symbols.js';
export {
  needsProjectSymbolsLoad,
  projectSymbols,
  projectSymbolsView,
  refreshRevision,
  scheduleDocumentRefresh,
  scheduleWorkspaceRefresh,
} from './project-symbols.js';

// ── Server lifecycle state ──────────────────────────────────────

export const enum ServerState {
  Starting = 'starting',
  Running = 'running',
  Stopped = 'stopped',
  Error = 'error',
}

// ── Sort order ──────────────────────────────────────────────────

export enum SortOrder {
  Natural = 'natural',
  Alphabetical = 'alphabetical',
  Accessibility = 'accessibility',
}

export const SORT_CYCLE: Record<SortOrder, SortOrder> = {
  [SortOrder.Natural]: SortOrder.Alphabetical,
  [SortOrder.Alphabetical]: SortOrder.Accessibility,
  [SortOrder.Accessibility]: SortOrder.Natural,
};

// ── Symbols state (discriminated union) ─────────────────────────

export type SymbolsState =
  | { readonly kind: 'empty' }
  | { readonly kind: 'loaded'; readonly response: WorkspaceSymbolsResponse }
  | { readonly kind: 'error'; readonly message: string };

// `LoadPhase` and `SolutionLoadProgress` live in `./load-progress.ts` ([SE-LOADING-FEEDBACK]).

const MAX_RETRIES = 3;
const RETRY_DELAY_MS = 2_000;

/** The active LSP language client. */
export const client = new Signal<LanguageClient | undefined>(undefined);

/** Whether that client's server is Running: what serves the tree and test locations. */
export const serverRunning = new Signal<boolean>(false);

/** Centralized server lifecycle state rendered by the status bar ([VSCODE-REACTIVITY-STATE]). */
export const serverState = new Signal<ServerState>(ServerState.Starting);

/** Path to the currently loaded solution file. */
export const solutionPath = new Signal<string | undefined>(undefined);

/** Successful task builds and host-observed output changes invalidate test discovery. */
export const buildCompleted = new Signal<number>(0);

/** A workspace folder gained or lost a top-level project or solution. [TEST-DISCOVERY-TARGETS] */
export const buildableFilesChanged = new Signal<number>(0);

/** Absolute path to the resolved .NET 10 SDK `dotnet` executable ([DIST-RUNTIME-ACQUIRE]). */
export const dotnetPath = new Signal<string | undefined>(undefined);

/** Current sort order for the solution explorer tree. */
export const sortOrder = new Signal<SortOrder>(SortOrder.Alphabetical);

/** Whether the solution explorer nests namespaces on `.` ([SE-TREE-NAMESPACE-NEST]). */
export const nestNamespaces = new Signal<boolean>(true);

/** Workspace symbols — empty, loaded, or error. */
export const symbolsState = new Signal<SymbolsState>({ kind: 'empty' });
const explorerDependencyOwner = Symbol();
symbolsState.subscribe((symbols) => {
  const projects = symbols.kind === 'loaded' ? symbols.response.projects : [];
  setTrackedProjects(
    explorerDependencyOwner,
    projects.map((project) => project.path),
  );
});

/** What the solution-loading pipeline is currently doing. */
export const loadPhase = new Signal<LoadPhase>({ kind: 'idle' });

/** Monotonic generation guarding solution selection (`pickAndLoad` / `load`). */
export const selectionGeneration = new Signal<number>(0);

/** Active `sharplsp/loadSolution` request id; unaffected by cancelled picker scans. */
export const activeLoadId = new Signal<number>(0);

/** Monotonic generation guarding async `workspaceSymbols` fetches ([VSCODE-REACTIVITY-STATE]). */
export const fetchGeneration = new Signal<number>(0);

/** Discovered solutions shown as tree rows when the picker is dismissed ([SE-SOLUTION]). */
export const solutionChoices = new Signal<readonly SolutionSelection[]>([]);

export interface LoadProgressViewUpdate {
  readonly progress: SolutionLoadProgress | undefined;
  /** Normalized project paths changed since last flush; `undefined` checks all nodes (terminal/reset). */
  readonly dirtyProjects: readonly string[] | undefined;
}

/** Coalescing window for per-project progress bursts on large solutions ([SE-LOADING-FEEDBACK]). */
const PROGRESS_COALESCE_MS = 32;
const pendingDirtyProjects = new Signal<Set<string>>(new Set());
const progressCoalesceTimer = new Signal<ReturnType<typeof setTimeout> | undefined>(undefined);

/** Per-language and per-project background load progress ([PERF-PROGRESSIVE-LOAD]). */
export const loadProgress = new Signal<SolutionLoadProgress | undefined>(undefined);

/** Languages awaiting terminal `ready`/`failed` after `sharplsp/loadSolution` ([HOVER-ERRORS]). */
export const pendingLoadLanguages = new Signal<ReadonlySet<LoadProgressLanguage>>(new Set());

/** Coalesced view of `loadProgress` for tree progress icons (flushed immediately on terminal events). */
export const loadProgressView = new Signal<LoadProgressViewUpdate>({
  progress: undefined,
  dirtyProjects: undefined,
});

/** Advance the centralized solution-selection generation and return the new token. */
export function nextSelectionGeneration(): number {
  const next = selectionGeneration.peek() + 1;
  selectionGeneration.value = next;
  return next;
}

/** Advance the centralized symbol-fetch generation and return the new token. */
export function nextFetchGeneration(): number {
  const next = fetchGeneration.peek() + 1;
  fetchGeneration.value = next;
  return next;
}

// ── Actions ─────────────────────────────────────────────────────

/** Cycle: natural -> alphabetical -> accessibility -> natural. */
export function cycleSortOrder(): void {
  const next = SORT_CYCLE[sortOrder.value];
  log.traceInfo(`Sort order: ${sortOrder.value} -> ${next}`);
  sortOrder.value = next;
}

/** Announce workspace scan started; returns identity token for {@link endLoadPhase}. */
export function beginDiscovery(): LoadPhase {
  const phase: LoadPhase = { kind: 'discovering' };
  loadPhase.value = phase;
  return phase;
}

/** Announce a solution load started; returns identity token for {@link endLoadPhase}. */
export function beginLoading(solutionFilePath: string): LoadPhase {
  const phase: LoadPhase = { kind: 'loading', solutionPath: solutionFilePath };
  loadPhase.value = phase;
  return phase;
}

/** Clear `phase` only if it is still the active phase token. */
export function endLoadPhase(phase: LoadPhase): void {
  if (loadPhase.value === phase) loadPhase.value = { kind: 'idle' };
}

/** Apply one `sharplsp/loadProgress` notification to reactive state, dropping stale solutions. */
export function recordLoadProgress(event: LoadProgressNotification): void {
  const phase = loadPhase.peek();
  const active = solutionPath.peek() ?? (phase.kind === 'loading' ? phase.solutionPath : undefined);
  if (
    active !== undefined &&
    event.solutionPath.length > 0 &&
    !samePath(active, event.solutionPath)
  ) {
    log.traceInfo(`Ignoring stale loadProgress for ${event.solutionPath} (active=${active})`);
    return;
  }
  if (event.loadId !== undefined && event.loadId !== activeLoadId.peek()) {
    log.traceInfo(`Ignoring loadProgress from superseded load ${String(event.loadId)}`);
    return;
  }
  const previous = loadProgress.value;
  const hadProjects = (previous?.projects.size ?? 0) > 0;
  const updated = applyLoadProgress(previous, event);
  const hasProject = event.project !== undefined && event.project.length > 0;
  if (event.phase === 'ready' || (event.phase === 'failed' && !hasProject)) {
    settlePendingLanguage(event.language);
  }
  if (updated === previous) {
    loadProgress.notify();
  } else {
    loadProgress.value = updated;
  }
  publishCoalescedProgress(updated, event.project, !hadProjects && updated.projects.size > 0);
  log.traceInfo(
    `Load progress: ${event.language} ${event.phase} ${String(event.done)}/${String(event.total)}` +
      (event.project !== undefined ? ` (${event.project})` : ''),
  );
}

/** Mark languages pending when a live `sharplsp/loadSolution` starts, closing the hover gap. */
export function markSidecarLoadPending(
  languages: readonly LoadProgressLanguage[] = ['csharp', 'fsharp'],
  loadId?: number,
): void {
  if (loadId !== undefined) activeLoadId.value = loadId;
  pendingLoadLanguages.value = new Set(languages);
}

/** Clear any active background load progress (e.g. on server stop or switch). */
export function clearLoadProgress(): void {
  clearProgressCoalesceTimer();
  pendingDirtyProjects.peek().clear();
  activeLoadId.value = 0;
  pendingLoadLanguages.value = new Set();
  loadProgress.value = undefined;
  loadProgressView.value = { progress: undefined, dirtyProjects: undefined };
}

/** Prepare state before loading `solutionFilePath`: drop stale state only when switching solutions. */
export function prepareSolutionSwitch(solutionFilePath: string): void {
  solutionChoices.value = [];
  const previous = solutionPath.peek();
  if (previous !== undefined && !samePath(previous, solutionFilePath)) {
    nextFetchGeneration();
    resetProjectSymbols();
    symbolsState.value = { kind: 'empty' };
  }
  const currentProgress = loadProgress.peek();
  if (
    currentProgress !== undefined &&
    currentProgress.solutionPath.length > 0 &&
    !samePath(currentProgress.solutionPath, solutionFilePath)
  ) {
    clearLoadProgress();
  }
  // Publish target path BEFORE `sharplsp/loadSolution` starts so early
  // `sharplsp/loadProgress` notifications for the new solution are accepted.
  solutionPath.value = solutionFilePath;
}

/** Load a solution file path and fetch workspace symbols. */
export async function loadSolution(solutionFilePath: string): Promise<void> {
  log.traceInfo(`Loading solution into state: ${solutionFilePath}`);
  prepareSolutionSwitch(solutionFilePath);
  const phase = beginLoading(solutionFilePath);
  try {
    solutionPath.value = solutionFilePath;
    await refresh();
  } finally {
    endLoadPhase(phase);
  }
}

/** Clear all solution state. */
export function clear(): void {
  log.traceInfo('Clearing solution state');
  nextSelectionGeneration();
  nextFetchGeneration();
  resetProjectSymbols();
  solutionPath.value = undefined;
  solutionChoices.value = [];
  symbolsState.value = { kind: 'empty' };
  loadPhase.value = { kind: 'idle' };
  clearRefreshQueue();
  clearLoadProgress();
}

/** Refresh workspace symbols from the LSP server. */
export async function refresh(): Promise<void> {
  const generation = nextFetchGeneration();
  const lsp = client.value;
  const solution = solutionPath.value;
  if (lsp === undefined || solution === undefined) {
    symbolsState.value = { kind: 'empty' };
    return;
  }
  await fetchWithRetry(lsp, solution, generation);
}

/** Refresh only owning loaded project(s) for source edits, or lazy list on structural change. */
export async function refreshPendingChanges(): Promise<void> {
  const { structural, docs } = takePendingRefresh();
  const symbols = symbolsState.peek();
  if (structural || docs.length === 0 || symbols.kind !== 'loaded') {
    await refresh();
    return;
  }
  const owners = owningLoadedProjects(docs, symbols.response.projects);
  await refreshLoadedProjectSymbols(
    client.peek(),
    solutionPath.peek(),
    () => solutionPath.peek(),
    owners,
  );
}

/** Lazy-load one project's symbols via `sharplsp/projectSymbols` ([PERF-PROGRESSIVE-LOAD]). */
export async function loadProjectSymbols(projectPath: string): Promise<void> {
  await fetchProjectSymbols(
    client.peek(),
    solutionPath.peek(),
    () => solutionPath.peek(),
    projectPath,
  );
}

// ── Internal ────────────────────────────────────────────────────

function isCurrentFetch(generation: number, solution: string): boolean {
  const active = solutionPath.value;
  return (
    generation === fetchGeneration.peek() && active !== undefined && samePath(active, solution)
  );
}

async function fetchWithRetry(
  lsp: LanguageClient,
  solution: string,
  generation: number,
): Promise<void> {
  for (let attempt = 0; attempt <= MAX_RETRIES; attempt++) {
    if (!isCurrentFetch(generation, solution)) return;
    if (await tryFetch(lsp, solution, attempt, generation)) return;
    if (attempt < MAX_RETRIES) await delay(RETRY_DELAY_MS);
  }
  if (!isCurrentFetch(generation, solution)) return;
  log.info('All workspace symbol retries exhausted');
  reconcilePendingOnFetchFailure();
  symbolsState.value = { kind: 'error', message: 'All retries exhausted' };
}

async function tryFetch(
  lsp: LanguageClient,
  solution: string,
  attempt: number,
  generation: number,
): Promise<boolean> {
  if (lsp.state !== State.Running) return false;
  try {
    const response = await lsp.sendRequest<WorkspaceSymbolsResponse>('sharplsp/workspaceSymbols', {
      solution,
      lazy: true,
    });
    if (!isCurrentFetch(generation, solution)) return true;
    narrowPendingLanguages(response);
    pruneRemovedProgressProjects(solution, response.projects);
    const toRefresh = seedProjectSymbols(response.projects);
    symbolsState.value = { kind: 'loaded', response };
    await refreshLoadedProjectSymbols(lsp, solution, () => solutionPath.peek(), toRefresh);
    return true;
  } catch (err: unknown) {
    return isCurrentFetch(generation, solution) ? handleFetchError(err, attempt) : true;
  }
}

function handleFetchError(err: unknown, attempt: number): boolean {
  const msg = getErrorMessage(err);
  if ((msg.includes('disposed') || msg.includes('connection')) && attempt < MAX_RETRIES) {
    return false;
  }
  log.info(`Failed to load workspace symbols: ${msg}`);
  reconcilePendingOnFetchFailure();
  symbolsState.value = { kind: 'error', message: msg };
  return true;
}

function publishCoalescedProgress(
  updated: SolutionLoadProgress,
  projectPath: string | undefined,
  immediateFirst: boolean,
): void {
  const terminal = projectPath === undefined || !isLoadProgressActive(updated);
  if (terminal) {
    pendingDirtyProjects.peek().clear();
    flushLoadProgressView(updated, undefined);
    return;
  }
  pendingDirtyProjects.peek().add(normalizePath(projectPath));
  if (immediateFirst) {
    flushLoadProgressView(updated, takeDirtyProjects());
    return;
  }
  if (progressCoalesceTimer.peek() !== undefined) return;
  progressCoalesceTimer.value = setTimeout(() => {
    progressCoalesceTimer.value = undefined;
    flushLoadProgressView(loadProgress.peek(), takeDirtyProjects());
  }, PROGRESS_COALESCE_MS);
}

function takeDirtyProjects(): readonly string[] {
  const bucket = pendingDirtyProjects.peek();
  const dirty = [...bucket];
  bucket.clear();
  return dirty;
}

function flushLoadProgressView(
  progress: SolutionLoadProgress | undefined,
  dirtyProjects: readonly string[] | undefined,
): void {
  clearProgressCoalesceTimer();
  loadProgressView.value = { progress, dirtyProjects };
}

function clearProgressCoalesceTimer(): void {
  const timer = progressCoalesceTimer.peek();
  if (timer === undefined) return;
  clearTimeout(timer);
  progressCoalesceTimer.value = undefined;
}

function settlePendingLanguage(language: LoadProgressLanguage): void {
  const current = pendingLoadLanguages.peek();
  if (!current.has(language)) return;
  const next = new Set(current);
  next.delete(language);
  pendingLoadLanguages.value = next;
}

/** Narrow pending languages monotonically to those in `expected` ([PERF-PROGRESSIVE-LOAD]). */
export function reconcilePendingLoadLanguages(expected: Iterable<LoadProgressLanguage>): void {
  const current = pendingLoadLanguages.peek();
  if (current.size === 0) return;
  const allowed = expected instanceof Set ? expected : new Set(expected);
  const next = new Set([...current].filter((lang) => allowed.has(lang)));
  if (next.size !== current.size) pendingLoadLanguages.value = next;
}

function narrowPendingLanguages(response: WorkspaceSymbolsResponse): void {
  reconcilePendingLoadLanguages(languagesInProjects(response.projects));
}

function reconcilePendingOnFetchFailure(): void {
  if (pendingLoadLanguages.peek().size === 0) return;
  if (!isLoadProgressActive(loadProgress.peek())) pendingLoadLanguages.value = new Set();
}

function pruneRemovedProgressProjects(
  solution: string,
  projects: readonly { readonly path: string }[],
): void {
  const progress = loadProgress.peek();
  if (progress === undefined || progress.projects.size === 0) return;
  if (progress.solutionPath.length > 0 && !samePath(progress.solutionPath, solution)) return;
  const valid = new Set(projects.map((p) => normalizePath(p.path)));
  const dirty = pendingDirtyProjects.peek();
  for (const key of [...progress.projects.keys()]) {
    if (!valid.has(key)) {
      progress.projects.delete(key);
      dirty.delete(key);
    }
  }
}

async function delay(ms: number): Promise<void> {
  await new Promise<void>((resolve) => {
    setTimeout(resolve, ms);
  });
}
