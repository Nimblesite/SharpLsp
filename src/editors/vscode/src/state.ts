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
import * as log from './log.js';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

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

export const SORT_CYCLE: Readonly<Record<SortOrder, SortOrder>> = {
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
const explorerDependencyOwner = Symbol();

export interface LoadProgressViewUpdate {
  readonly progress: SolutionLoadProgress | undefined;
  /** Normalized project paths changed since last flush; `undefined` checks all nodes (terminal/reset). */
  readonly dirtyProjects: readonly string[] | undefined;
}

/** Coalescing window for per-project progress bursts on large solutions ([SE-LOADING-FEEDBACK]). */
const PROGRESS_COALESCE_MS = 32;

/** Advance the centralized solution-selection generation and return the new token. */
export function nextSelectionGeneration(app: App): number {
  const next = app.selectionGeneration.peek() + 1;
  app.selectionGeneration.value = next;
  return next;
}

/** Advance the centralized symbol-fetch generation and return the new token. */
export function nextFetchGeneration(app: App): number {
  const next = app.fetchGeneration.peek() + 1;
  app.fetchGeneration.value = next;
  return next;
}

/** Track the dependencies of whatever projects the explorer is showing. Returns a dispose function. */
export function trackExplorerProjects(app: App): () => void {
  return app.symbolsState.subscribe((symbols) => {
    const projects = symbols.kind === 'loaded' ? symbols.response.projects : [];
    setTrackedProjects(
      app,
      explorerDependencyOwner,
      projects.map((project) => project.path),
    );
  });
}

// ── Actions ─────────────────────────────────────────────────────

/** Cycle: natural -> alphabetical -> accessibility -> natural. */
export function cycleSortOrder(app: App): void {
  const next = SORT_CYCLE[app.sortOrder.value];
  log.traceInfo(app, `Sort order: ${app.sortOrder.value} -> ${next}`);
  app.sortOrder.value = next;
}

/** Announce workspace scan started; returns identity token for {@link endLoadPhase}. */
export function beginDiscovery(app: App): LoadPhase {
  const phase: LoadPhase = { kind: 'discovering' };
  app.loadPhase.value = phase;
  return phase;
}

/** Announce a solution load started; returns identity token for {@link endLoadPhase}. */
export function beginLoading(app: App, solutionFilePath: string): LoadPhase {
  const phase: LoadPhase = { kind: 'loading', solutionPath: solutionFilePath };
  app.loadPhase.value = phase;
  return phase;
}

/** Clear `phase` only if it is still the active phase token. */
export function endLoadPhase(app: App, phase: LoadPhase): void {
  if (app.loadPhase.value === phase) app.loadPhase.value = { kind: 'idle' };
}

/** Apply one `sharplsp/loadProgress` notification to reactive state, dropping stale solutions. */
export function recordLoadProgress(app: App, event: LoadProgressNotification): void {
  const phase = app.loadPhase.peek();
  const active =
    app.solutionPath.peek() ?? (phase.kind === 'loading' ? phase.solutionPath : undefined);
  if (
    active !== undefined &&
    event.solutionPath.length > 0 &&
    !samePath(active, event.solutionPath)
  ) {
    log.traceInfo(app, `Ignoring stale loadProgress for ${event.solutionPath} (active=${active})`);
    return;
  }
  if (event.loadId !== undefined && event.loadId !== app.activeLoadId.peek()) {
    log.traceInfo(app, `Ignoring loadProgress from superseded load ${String(event.loadId)}`);
    return;
  }
  const previous = app.loadProgress.value;
  const hadProjects = (previous?.projects.size ?? 0) > 0;
  const updated = applyLoadProgress(previous, event);
  const hasProject = event.project !== undefined && event.project.length > 0;
  if (event.phase === 'ready' || (event.phase === 'failed' && !hasProject)) {
    settlePendingLanguage(app, event.language);
  }
  if (updated === previous) {
    app.loadProgress.notify();
  } else {
    app.loadProgress.value = updated;
  }
  publishCoalescedProgress(app, updated, event.project, !hadProjects && updated.projects.size > 0);
  log.traceInfo(
    app,
    `Load progress: ${event.language} ${event.phase} ${String(event.done)}/${String(event.total)}` +
      (event.project !== undefined ? ` (${event.project})` : ''),
  );
}

/** Mark languages pending when a live `sharplsp/loadSolution` starts, closing the hover gap. */
export function markSidecarLoadPending(
  app: App,
  languages: readonly LoadProgressLanguage[] = ['csharp', 'fsharp'],
  loadId?: number,
): void {
  if (loadId !== undefined) app.activeLoadId.value = loadId;
  app.pendingLoadLanguages.value = new Set(languages);
}

/** Clear any active background load progress (e.g. on server stop or switch). */
export function clearLoadProgress(app: App): void {
  clearProgressCoalesceTimer(app);
  app.pendingDirtyProjects.peek().clear();
  app.activeLoadId.value = 0;
  app.pendingLoadLanguages.value = new Set();
  app.loadProgress.value = undefined;
  app.loadProgressView.value = { progress: undefined, dirtyProjects: undefined };
}

/** Prepare state before loading `solutionFilePath`: drop stale state only when switching solutions. */
export function prepareSolutionSwitch(app: App, solutionFilePath: string): void {
  app.solutionChoices.value = [];
  const previous = app.solutionPath.peek();
  if (previous !== undefined && !samePath(previous, solutionFilePath)) {
    nextFetchGeneration(app);
    resetProjectSymbols(app);
    app.symbolsState.value = { kind: 'empty' };
  }
  const currentProgress = app.loadProgress.peek();
  if (
    currentProgress !== undefined &&
    currentProgress.solutionPath.length > 0 &&
    !samePath(currentProgress.solutionPath, solutionFilePath)
  ) {
    clearLoadProgress(app);
  }
  // Publish target path BEFORE `sharplsp/loadSolution` starts so early
  // `sharplsp/loadProgress` notifications for the new solution are accepted.
  app.solutionPath.value = solutionFilePath;
}

/** Load a solution file path and fetch workspace symbols. */
export async function loadSolution(app: App, solutionFilePath: string): Promise<void> {
  log.traceInfo(app, `Loading solution into state: ${solutionFilePath}`);
  prepareSolutionSwitch(app, solutionFilePath);
  const phase = beginLoading(app, solutionFilePath);
  try {
    app.solutionPath.value = solutionFilePath;
    await refresh(app);
  } finally {
    endLoadPhase(app, phase);
  }
}

/** Clear all solution state. */
export function clear(app: App): void {
  log.traceInfo(app, 'Clearing solution state');
  nextSelectionGeneration(app);
  nextFetchGeneration(app);
  resetProjectSymbols(app);
  app.solutionPath.value = undefined;
  app.solutionChoices.value = [];
  app.symbolsState.value = { kind: 'empty' };
  app.loadPhase.value = { kind: 'idle' };
  clearRefreshQueue(app);
  clearLoadProgress(app);
}

/** Refresh workspace symbols from the LSP server; settles once the newest fetch has. */
export async function refresh(app: App): Promise<void> {
  const generation = nextFetchGeneration(app);
  const lsp = app.client.value;
  const solution = app.solutionPath.value;
  if (lsp === undefined || solution === undefined) {
    app.symbolsState.value = { kind: 'empty' };
    return;
  }
  app.newestFetch.value = fetchWithRetry(app, lsp, solution, generation);
  await newestFetchSettled(app);
}

/** An overtaken fetch shows nothing, so its caller waits for the one that overtook it. */
async function newestFetchSettled(app: App): Promise<void> {
  const fetch = app.newestFetch.peek();
  await fetch;
  if (fetch !== app.newestFetch.peek()) await newestFetchSettled(app);
}

/** Refresh only owning loaded project(s) for source edits, or lazy list on structural change. */
export async function refreshPendingChanges(app: App): Promise<void> {
  const { structural, docs } = takePendingRefresh(app);
  const symbols = app.symbolsState.peek();
  if (structural || docs.length === 0 || symbols.kind !== 'loaded') {
    await refresh(app);
    return;
  }
  const owners = owningLoadedProjects(app, docs, symbols.response.projects);
  await refreshLoadedProjectSymbols(
    app,
    app.client.peek(),
    app.solutionPath.peek(),
    () => app.solutionPath.peek(),
    owners,
  );
}

/** Lazy-load one project's symbols via `sharplsp/projectSymbols` ([PERF-PROGRESSIVE-LOAD]). */
export async function loadProjectSymbols(app: App, projectPath: string): Promise<void> {
  await fetchProjectSymbols(
    app,
    app.client.peek(),
    app.solutionPath.peek(),
    () => app.solutionPath.peek(),
    projectPath,
  );
}

// ── Internal ────────────────────────────────────────────────────

function isCurrentFetch(app: App, generation: number, solution: string): boolean {
  const active = app.solutionPath.value;
  return (
    generation === app.fetchGeneration.peek() && active !== undefined && samePath(active, solution)
  );
}

async function fetchWithRetry(
  app: App,
  lsp: LanguageClient,
  solution: string,
  generation: number,
): Promise<void> {
  for (let attempt = 0; attempt <= MAX_RETRIES; attempt++) {
    if (!isCurrentFetch(app, generation, solution)) return;
    if (await tryFetch(app, lsp, solution, attempt, generation)) return;
    if (attempt < MAX_RETRIES) await delay(RETRY_DELAY_MS);
  }
  if (!isCurrentFetch(app, generation, solution)) return;
  log.info(app, 'All workspace symbol retries exhausted');
  reconcilePendingOnFetchFailure(app);
  app.symbolsState.value = { kind: 'error', message: 'All retries exhausted' };
}

async function tryFetch(
  app: App,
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
    if (!isCurrentFetch(app, generation, solution)) return true;
    narrowPendingLanguages(app, response);
    pruneRemovedProgressProjects(app, solution, response.projects);
    const toRefresh = seedProjectSymbols(app, response.projects);
    app.symbolsState.value = { kind: 'loaded', response };
    await refreshLoadedProjectSymbols(app, lsp, solution, () => app.solutionPath.peek(), toRefresh);
    return true;
  } catch (err: unknown) {
    return isCurrentFetch(app, generation, solution) ? handleFetchError(app, err, attempt) : true;
  }
}

function handleFetchError(app: App, err: unknown, attempt: number): boolean {
  const msg = getErrorMessage(err);
  if ((msg.includes('disposed') || msg.includes('connection')) && attempt < MAX_RETRIES) {
    return false;
  }
  log.info(app, `Failed to load workspace symbols: ${msg}`);
  reconcilePendingOnFetchFailure(app);
  app.symbolsState.value = { kind: 'error', message: msg };
  return true;
}

function publishCoalescedProgress(
  app: App,
  updated: SolutionLoadProgress,
  projectPath: string | undefined,
  immediateFirst: boolean,
): void {
  const terminal = projectPath === undefined || !isLoadProgressActive(updated);
  if (terminal) {
    app.pendingDirtyProjects.peek().clear();
    flushLoadProgressView(app, updated, undefined);
    return;
  }
  app.pendingDirtyProjects.peek().add(normalizePath(projectPath));
  if (immediateFirst) {
    flushLoadProgressView(app, updated, takeDirtyProjects(app));
    return;
  }
  if (app.progressCoalesceTimer.peek() !== undefined) return;
  app.progressCoalesceTimer.value = setTimeout(() => {
    app.progressCoalesceTimer.value = undefined;
    flushLoadProgressView(app, app.loadProgress.peek(), takeDirtyProjects(app));
  }, PROGRESS_COALESCE_MS);
}

function takeDirtyProjects(app: App): readonly string[] {
  const bucket = app.pendingDirtyProjects.peek();
  const dirty = [...bucket];
  bucket.clear();
  return dirty;
}

function flushLoadProgressView(
  app: App,
  progress: SolutionLoadProgress | undefined,
  dirtyProjects: readonly string[] | undefined,
): void {
  clearProgressCoalesceTimer(app);
  app.loadProgressView.value = { progress, dirtyProjects };
}

function clearProgressCoalesceTimer(app: App): void {
  const timer = app.progressCoalesceTimer.peek();
  if (timer === undefined) return;
  clearTimeout(timer);
  app.progressCoalesceTimer.value = undefined;
}

function settlePendingLanguage(app: App, language: LoadProgressLanguage): void {
  const current = app.pendingLoadLanguages.peek();
  if (!current.has(language)) return;
  const next = new Set(current);
  next.delete(language);
  app.pendingLoadLanguages.value = next;
}

/** Narrow pending languages monotonically to those in `expected` ([PERF-PROGRESSIVE-LOAD]). */
export function reconcilePendingLoadLanguages(
  app: App,
  expected: Iterable<LoadProgressLanguage>,
): void {
  const current = app.pendingLoadLanguages.peek();
  if (current.size === 0) return;
  const allowed = expected instanceof Set ? expected : new Set(expected);
  const next = new Set([...current].filter((lang) => allowed.has(lang)));
  if (next.size !== current.size) app.pendingLoadLanguages.value = next;
}

function narrowPendingLanguages(app: App, response: WorkspaceSymbolsResponse): void {
  reconcilePendingLoadLanguages(app, languagesInProjects(response.projects));
}

function reconcilePendingOnFetchFailure(app: App): void {
  if (app.pendingLoadLanguages.peek().size === 0) return;
  if (!isLoadProgressActive(app.loadProgress.peek())) app.pendingLoadLanguages.value = new Set();
}

function pruneRemovedProgressProjects(
  app: App,
  solution: string,
  projects: readonly { readonly path: string }[],
): void {
  const progress = app.loadProgress.peek();
  if (progress === undefined || progress.projects.size === 0) return;
  if (progress.solutionPath.length > 0 && !samePath(progress.solutionPath, solution)) return;
  const valid = new Set(projects.map((p) => normalizePath(p.path)));
  const dirty = app.pendingDirtyProjects.peek();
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
