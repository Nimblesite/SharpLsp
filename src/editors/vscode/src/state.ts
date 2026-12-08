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
import { Signal } from './signals.js';
import { type SolutionSelection } from './solution.js';
import * as log from './log.js';
import { getErrorMessage } from './utils.js';

export type { LoadPhase, LoadProgressNotification, SolutionLoadProgress };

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

// ── Symbols state (discriminated union) ─────────────────────────

export type SymbolsState =
  | { readonly kind: 'empty' }
  | { readonly kind: 'loaded'; readonly response: WorkspaceSymbolsResponse }
  | { readonly kind: 'error'; readonly message: string };

// ── Load-phase feedback ───────────────────────────────────────────
// `LoadPhase` and `SolutionLoadProgress` live in `./load-progress.ts`
// ([SE-LOADING-FEEDBACK], [PERF-PROGRESSIVE-LOAD]) and are re-exported above.

// ── Centralized reactive state ──────────────────────────────────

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

/**
 * Absolute path to the `dotnet` executable of the acquired/located .NET 10 SDK
 * (see [DIST-RUNTIME-ACQUIRE]). Set after activation resolves the SDK; consumed
 * by features that spawn `dotnet` (e.g. F# Interactive) so they work even when
 * `dotnet` is not on `$PATH` — the exact case after an off-PATH SDK install.
 */
export const dotnetPath = new Signal<string | undefined>(undefined);

/** Current sort order for the solution explorer tree. */
export const sortOrder = new Signal<SortOrder>(SortOrder.Alphabetical);

/** Whether the solution explorer nests namespaces on `.` ([SE-TREE-NAMESPACE-NEST]). */
export const nestNamespaces = new Signal<boolean>(true);

/** Workspace symbols — empty, loaded, or error. */
export const symbolsState = new Signal<SymbolsState>({ kind: 'empty' });

/** What the solution-loading pipeline is currently doing. */
export const loadPhase = new Signal<LoadPhase>({ kind: 'idle' });

/** Monotonic generation guarding solution selection (`pickAndLoad` / `load`). */
export const selectionGeneration = new Signal<number>(0);

/** Monotonic revision triggered after debounced source or solution file changes. */
export const refreshRevision = new Signal<number>(0);

const refreshDebounceTimer = new Signal<ReturnType<typeof setTimeout> | undefined>(undefined);
/** Monotonic generation guarding async `workspaceSymbols` fetches ([VSCODE-REACTIVITY-STATE]). */
export const fetchGeneration = new Signal<number>(0);

/** Schedule a debounced `refreshRevision` tick after source or solution file changes. */
export function scheduleWorkspaceRefresh(delayMs: number): void {
  clearRefreshDebounceTimer();
  refreshDebounceTimer.value = setTimeout(() => {
    refreshDebounceTimer.value = undefined;
    refreshRevision.value = refreshRevision.peek() + 1;
  }, delayMs);
}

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
  const previous = loadProgress.value;
  const hadProjects = (previous?.projects.size ?? 0) > 0;
  const updated = applyLoadProgress(previous, event);
  if (event.phase === 'ready' || event.phase === 'failed') {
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
): void {
  pendingLoadLanguages.value = new Set(languages);
}

/** Clear any active background load progress (e.g. on server stop or switch). */
export function clearLoadProgress(): void {
  clearProgressCoalesceTimer();
  pendingDirtyProjects.peek().clear();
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
  solutionPath.value = undefined;
  solutionChoices.value = [];
  symbolsState.value = { kind: 'empty' };
  loadPhase.value = { kind: 'idle' };
  clearRefreshDebounceTimer();
  clearLoadProgress();
}

/** Refresh workspace symbols from the LSP server. */
export async function refresh(): Promise<void> {
  const generation = nextFetchGeneration();
  const lsp = client.value;
  const solution = solutionPath.value;
  if (lsp === undefined || solution === undefined) {
    log.traceInfo('Refresh skipped: no client or solution');
    symbolsState.value = { kind: 'empty' };
    return;
  }

  log.traceInfo(`Refreshing workspace symbols for ${solution}`);
  await fetchWithRetry(lsp, solution, generation);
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
  symbolsState.value = { kind: 'error', message: 'All retries exhausted' };
}

async function tryFetch(
  lsp: LanguageClient,
  solution: string,
  attempt: number,
  generation: number,
): Promise<boolean> {
  if (lsp.state !== State.Running) {
    log.traceInfo(
      `LSP not running (state=${String(lsp.state)}), ` +
        `attempt ${String(attempt + 1)}/${String(MAX_RETRIES)}`,
    );
    return false;
  }

  try {
    const response = await lsp.sendRequest<WorkspaceSymbolsResponse>('sharplsp/workspaceSymbols', {
      solution,
    });
    if (!isCurrentFetch(generation, solution)) {
      log.traceInfo(`Discarding stale workspaceSymbols response for ${solution}`);
      return true;
    }
    logSymbolCounts(response);
    narrowPendingLanguages(response);
    symbolsState.value = { kind: 'loaded', response };
    return true;
  } catch (err: unknown) {
    return isCurrentFetch(generation, solution) ? handleFetchError(err, attempt) : true;
  }
}

function handleFetchError(err: unknown, attempt: number): boolean {
  const msg = getErrorMessage(err);
  if (isTransient(msg) && attempt < MAX_RETRIES) {
    log.traceInfo(`Transient failure (${String(attempt + 1)}/${String(MAX_RETRIES)}): ${msg}`);
    return false;
  }
  log.info(`Failed to load workspace symbols: ${msg}`);
  symbolsState.value = { kind: 'error', message: msg };
  return true;
}

function isTransient(message: string): boolean {
  return message.includes('disposed') || message.includes('connection');
}

function logSymbolCounts(response: WorkspaceSymbolsResponse): void {
  let count = 0;
  for (const project of response.projects) {
    for (const file of project.symbols) {
      count += file.symbols.length;
    }
  }
  log.traceInfo(
    `Symbols loaded: ${String(response.projects.length)} projects, ` +
      `${String(count)} top-level symbols`,
  );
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

function narrowPendingLanguages(response: WorkspaceSymbolsResponse): void {
  const current = pendingLoadLanguages.peek();
  if (current.size === 0) return;
  const present = languagesInProjects(response.projects);
  const next = new Set([...current].filter((lang) => present.has(lang)));
  if (next.size !== current.size) pendingLoadLanguages.value = next;
}

function clearRefreshDebounceTimer(): void {
  const timer = refreshDebounceTimer.peek();
  if (timer === undefined) return;
  clearTimeout(timer);
  refreshDebounceTimer.value = undefined;
}

async function delay(ms: number): Promise<void> {
  await new Promise<void>((resolve) => {
    setTimeout(resolve, ms);
  });
}
