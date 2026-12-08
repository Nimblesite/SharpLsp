/**
 * Reactive background solution-load progress state and Solution Explorer view
 * progress bar. Consumes `sharplsp/loadProgress` notifications without
 * blocking the tree or editor UI. Implements [PERF-PROGRESSIVE-LOAD] and
 * [SE-LOADING-FEEDBACK].
 */
import { Disposable, type Progress, window } from 'vscode';
import { VIEW_SOLUTION_EXPLORER } from './constants.js';
import type * as Model from './load-progress-model.generated.js';
import { fileNameOf, fileStemOf, hasExtension, normalizePath, samePath } from './paths';
import { effect, type Signal } from './signals.js';

/** Language sidecar emitting a `sharplsp/loadProgress` notification. */
export type LoadProgressLanguage = Model.LoadProgressLanguage['kind'];

/** Lifecycle phase reported per project (`restoring|loading|loaded|failed`) or language (`ready|failed`). */
export type LoadProgressPhase = Model.LoadProgressPhase['kind'];

type OptionalNotificationField = 'project' | 'message' | 'loadId';

/** Normalized `sharplsp/loadProgress` payload ([PERF-PROGRESSIVE-LOAD]). */
export type LoadProgressNotification = Readonly<
  Omit<Model.LoadProgressNotification, OptionalNotificationField | 'language' | 'phase'> &
    Partial<Pick<Model.LoadProgressNotification, OptionalNotificationField>> & {
      language: LoadProgressLanguage;
      phase: LoadProgressPhase;
    }
>;

/** Client-side solution selection / tree-fetch phase ([SE-LOADING-FEEDBACK]). */
export type LoadPhase =
  | { readonly kind: 'idle' }
  | { readonly kind: 'discovering' }
  | { readonly kind: 'loading'; readonly solutionPath: string };

/** Live load status of one project in the active solution. */
export interface ProjectLoadState {
  readonly path: string;
  readonly name: string;
  readonly language: LoadProgressLanguage;
  readonly phase: LoadProgressPhase;
  readonly message?: string;
}

/** Live load status of one language compiler for the active solution. */
export interface LanguageLoadState {
  readonly language: LoadProgressLanguage;
  readonly phase: LoadProgressPhase;
  readonly done: number;
  readonly total: number;
  readonly active: boolean;
  readonly activeProject?: string;
  readonly message?: string;
}

/** Aggregated background load progress for one solution (mutated in-place per burst to avoid O(N^2) map clones). */
export interface SolutionLoadProgress {
  readonly solutionPath: string;
  readonly languages: Map<LoadProgressLanguage, LanguageLoadState>;
  readonly projects: Map<string, ProjectLoadState>;
  revision: number;
}

/** Human-readable progress summary shared by the progress bar and status bar. */
export interface LoadProgressSummary {
  readonly text: string;
  readonly statusText: string;
  readonly tooltip: string;
  readonly percent?: number;
}

/** Validate and narrow an untrusted `sharplsp/loadProgress` notification payload. */
export function parseLoadProgressNotification(raw: unknown): LoadProgressNotification | undefined {
  if (typeof raw !== 'object' || raw === null) return undefined;
  const solutionPath = readStringField(raw, 'solutionPath') ?? '';
  const language = readLanguageField(raw);
  const phase = readPhaseField(raw);
  if (language === undefined || phase === undefined) return undefined;
  const done = readNumberField(raw, 'done') ?? 0;
  const total = readNumberField(raw, 'total') ?? 0;
  const project = readStringField(raw, 'project');
  const message = readStringField(raw, 'message');
  const loadId = readNumberField(raw, 'loadId');
  return {
    solutionPath,
    language,
    phase,
    done,
    total,
    ...(project !== undefined && project.length > 0 ? { project } : {}),
    ...(message !== undefined && message.length > 0 ? { message } : {}),
    ...(loadId !== undefined && loadId > 0 && Number.isSafeInteger(loadId) ? { loadId } : {}),
  };
}

/** Whether a language load notification leaves that language still in flight. */
export function isLanguageLoadActive(event: LoadProgressNotification): boolean {
  if (event.phase === 'ready') return false;
  if (event.phase === 'restoring' || event.phase === 'loading') return true;
  // Project-scoped `loaded` or `failed` never ends the language, even when done === total.
  return event.project !== undefined && event.project.length > 0;
}

/** Apply one `sharplsp/loadProgress` event in O(1) without cloning project maps on large solutions. */
export function applyLoadProgress(
  current: SolutionLoadProgress | undefined,
  event: LoadProgressNotification,
): SolutionLoadProgress {
  const reuse =
    current !== undefined &&
    (event.solutionPath.length === 0 ||
      current.solutionPath.length === 0 ||
      samePath(current.solutionPath, event.solutionPath));
  const target: SolutionLoadProgress = reuse
    ? current
    : {
        solutionPath: event.solutionPath,
        languages: new Map(),
        projects: new Map(),
        revision: 0,
      };
  const active = isLanguageLoadActive(event);
  const previousLang = target.languages.get(event.language);
  target.languages.set(event.language, toLanguageState(event, active, previousLang));
  updateProjects(target.projects, event, active);
  target.revision += 1;
  return target;
}

/** Whether any language sidecar is still restoring or loading projects. */
export function isLoadProgressActive(progress: SolutionLoadProgress | undefined): boolean {
  if (progress === undefined) return false;
  for (const lang of progress.languages.values()) {
    if (lang.active) return true;
  }
  return false;
}

/** Return `progress` only when it belongs to `solutionPath` (or has no path yet). */
export function progressForSolution(
  progress: SolutionLoadProgress | undefined,
  solutionPath: string | undefined,
): SolutionLoadProgress | undefined {
  if (progress === undefined || solutionPath === undefined) return undefined;
  if (progress.solutionPath.length === 0) return progress;
  return samePath(progress.solutionPath, solutionPath) ? progress : undefined;
}

/** Look up one project's live load status by normalized path. */
export function projectLoadStateFor(
  progress: SolutionLoadProgress | undefined,
  projectPath: string,
): ProjectLoadState | undefined {
  if (progress === undefined) return undefined;
  return progress.projects.get(normalizePath(projectPath));
}

/** Build the reactive progress summary for both view-title progress and status bar. */
export function summarizeLoadProgress(
  phase: LoadPhase,
  progress: SolutionLoadProgress | undefined,
  pendingLanguages?: ReadonlySet<LoadProgressLanguage>,
  solutionPath?: string,
): LoadProgressSummary | undefined {
  if (phase.kind === 'discovering') {
    return {
      text: 'Searching for solutions…',
      statusText: 'Searching…',
      tooltip: 'SharpLsp: Searching for solutions…',
    };
  }
  if (progress !== undefined && isLoadProgressActive(progress)) {
    return summarizeActiveProgress(progress);
  }
  const loadingPath =
    phase.kind === 'loading'
      ? phase.solutionPath
      : (pendingLanguages?.size ?? 0) > 0
        ? solutionPath
        : undefined;
  if (loadingPath !== undefined) {
    const name = fileNameOf(loadingPath);
    return {
      text: `Loading ${name}…`,
      statusText: `Loading ${name}…`,
      tooltip: `SharpLsp: Loading ${name}… — click to restart`,
    };
  }
  return undefined;
}

/** Languages present among a solution's project paths (`.csproj`/`.vbproj` -> csharp, `.fsproj` -> fsharp). */
export function languagesInProjects(
  projects: readonly { readonly path: string }[],
): ReadonlySet<LoadProgressLanguage> {
  const present = new Set<LoadProgressLanguage>();
  for (const project of projects) {
    if (hasExtension(project.path, '.fsproj')) present.add('fsharp');
    if (hasExtension(project.path, '.csproj', '.vbproj')) present.add('csharp');
  }
  return present;
}

/** The hover a document gets while its language's compiler loads ([PERF-PROGRESSIVE-LOAD]). */
export const LOADING_HOVER = 'Loading solution…';

/** Whether `text` is the loading notice rather than a compiler's answer. */
export function isLoadingHover(text: string): boolean {
  return text.startsWith(LOADING_HOVER);
}

/**
 * Prompt non-blocking hover message while `languageId`'s sidecar is still
 * actively loading (or before the first `loadProgress` arrives while
 * `loadPhase` is `loading`); `undefined` once the language reaches terminal
 * `ready`/`failed` so normal semantic hover answers ([PERF-PROGRESSIVE-LOAD],
 * [HOVER-ERRORS]).
 */
export function loadingHoverMessage(
  phase: LoadPhase,
  progress: SolutionLoadProgress | undefined,
  languageId: string,
  pendingLanguages?: ReadonlySet<LoadProgressLanguage>,
): string | undefined {
  const language: LoadProgressLanguage | undefined =
    languageId === 'csharp' || languageId === 'fsharp' ? languageId : undefined;
  if (language === undefined) return undefined;
  const langState = progress?.languages.get(language);
  if (langState !== undefined) {
    if (!langState.active) return undefined;
    const detail =
      langState.total > 0 ? ` (${String(langState.done)}/${String(langState.total)} projects)` : '';
    return `${LOADING_HOVER}${detail}`;
  }
  if (pendingLanguages?.has(language) === true) return LOADING_HOVER;
  return phase.kind === 'loading' ? LOADING_HOVER : undefined;
}

/** Drive VS Code's Solution Explorer title progress bar reactively from signals. */
export function wireLoadProgressBar(
  phaseSignal: Signal<LoadPhase>,
  progressSignal: Signal<SolutionLoadProgress | undefined>,
  pendingSignal?: Signal<ReadonlySet<LoadProgressLanguage>>,
  solutionSignal?: Signal<string | undefined>,
): Disposable {
  let activeBar: ActiveProgressBar | undefined;
  let progressState: ProgressBarTrack = { percent: 0, determinate: false };
  const finish = (): void => {
    progressState = { percent: 0, determinate: false };
    if (activeBar === undefined) return;
    const closing = activeBar;
    activeBar = undefined;
    closing.closed = true;
    closing.resolve();
  };
  const reportCurrent = (bar: ActiveProgressBar, summary: LoadProgressSummary): void => {
    progressState = reportProgressBar(bar, summary, progressState);
  };
  const disposeEffect = effect(() => {
    const summary = summarizeLoadProgress(
      phaseSignal.value,
      progressSignal.value,
      pendingSignal?.value,
      solutionSignal?.value,
    );
    if (summary === undefined) {
      finish();
      return;
    }
    if (activeBar === undefined) {
      progressState = { percent: 0, determinate: false };
      startProgressBar(
        (bar) => {
          activeBar = bar;
        },
        (bar) => {
          const current = summarizeLoadProgress(
            phaseSignal.peek(),
            progressSignal.peek(),
            pendingSignal?.peek(),
            solutionSignal?.peek(),
          );
          if (current !== undefined) reportCurrent(bar, current);
        },
      );
      return;
    }
    reportCurrent(activeBar, summary);
  });
  return new Disposable(() => {
    disposeEffect();
    finish();
  });
}

// ── Internal helpers ─────────────────────────────────────────────

interface ActiveProgressBar {
  reporter?: Progress<{ message?: string; increment?: number }>;
  closed: boolean;
  readonly resolve: () => void;
}

interface ProgressBarTrack {
  readonly percent: number;
  readonly determinate: boolean;
}

function startProgressBar(
  onCreated: (bar: ActiveProgressBar) => void,
  onReady: (bar: ActiveProgressBar) => void,
): void {
  let resolveBar = (): void => {
    // Assigned synchronously inside the Promise executor below.
  };
  const done = new Promise<void>((resolve) => {
    resolveBar = resolve;
  });
  const bar: ActiveProgressBar = { closed: false, resolve: resolveBar };
  // Publish handle BEFORE calling withProgress: native VS Code invokes the task
  // callback synchronously before withProgress returns.
  onCreated(bar);
  void window.withProgress({ location: { viewId: VIEW_SOLUTION_EXPLORER } }, async (progress) => {
    if (bar.closed) return;
    bar.reporter = progress;
    onReady(bar);
    await done;
  });
}

function reportProgressBar(
  bar: ActiveProgressBar,
  summary: LoadProgressSummary,
  previous: ProgressBarTrack,
): ProgressBarTrack {
  if (bar.reporter === undefined) return previous;
  const determinate = previous.determinate || summary.percent !== undefined;
  const nextPercent =
    summary.percent !== undefined && summary.percent > previous.percent
      ? summary.percent
      : previous.percent;
  const delta = nextPercent - previous.percent;
  // Once determinate, VS Code's withCompositeProgress switches back to infinite
  // if `increment` is omitted; always pass `increment: delta` (including 0).
  bar.reporter.report({
    message: summary.text,
    ...(determinate ? { increment: delta } : {}),
  });
  return { percent: nextPercent, determinate };
}

function toLanguageState(
  event: LoadProgressNotification,
  active: boolean,
  previous: LanguageLoadState | undefined,
): LanguageLoadState {
  const activeProject =
    event.project !== undefined && event.project.length > 0 ? event.project : undefined;
  const phase =
    active &&
    event.phase === 'failed' &&
    previous?.active === true &&
    (previous.phase === 'restoring' || previous.phase === 'loading')
      ? previous.phase
      : event.phase;
  const total = event.total > 0 ? event.total : !active ? (previous?.total ?? 0) : 0;
  const sameActivePhase = previous?.active === true && previous.phase === phase;
  const rawDone = !active && event.done === 0 ? total : Math.max(0, event.done);
  const done = sameActivePhase ? Math.max(previous.done, rawDone) : rawDone;
  return {
    language: event.language,
    phase,
    done,
    total,
    active,
    ...(activeProject !== undefined ? { activeProject } : {}),
    ...(event.message !== undefined ? { message: event.message } : {}),
  };
}

function updateProjects(
  projects: Map<string, ProjectLoadState>,
  event: LoadProgressNotification,
  active: boolean,
): void {
  if (event.project !== undefined && event.project.length > 0) {
    projects.set(normalizePath(event.project), {
      path: event.project,
      name: fileStemOf(event.project),
      language: event.language,
      phase: event.phase === 'ready' ? 'loaded' : event.phase,
      ...(event.message !== undefined ? { message: event.message } : {}),
    });
  }
  if (!active) {
    const settledPhase: LoadProgressPhase = event.phase === 'failed' ? 'failed' : 'loaded';
    settleLanguageProjects(projects, event.language, settledPhase, event.message);
  }
}

function settleLanguageProjects(
  projects: Map<string, ProjectLoadState>,
  language: LoadProgressLanguage,
  terminal: LoadProgressPhase,
  message: string | undefined,
): void {
  for (const [key, item] of projects) {
    if (item.language !== language) continue;
    if (item.phase !== 'restoring' && item.phase !== 'loading') continue;
    projects.set(key, {
      ...item,
      phase: terminal,
      ...(message !== undefined ? { message } : {}),
    });
  }
}

const RESTORE_PERCENT_SHARE = 40;
const LOAD_PERCENT_SHARE = 59;

function summarizeActiveProgress(progress: SolutionLoadProgress): LoadProgressSummary {
  const { done, total, restoring, activeProject } = aggregateCounts(progress);
  const verb = restoring ? 'Restoring' : 'Loading';
  const name = progress.solutionPath.length > 0 ? fileNameOf(progress.solutionPath) : 'solution';
  const countText =
    total > 0 ? `${verb} ${String(done)}/${String(total)} projects` : `${verb} ${name}…`;
  const text =
    activeProject !== undefined ? `${countText} — ${fileStemOf(activeProject)}` : countText;
  const statusText = total > 0 ? `${verb} ${String(done)}/${String(total)}` : `${verb} ${name}…`;
  const percent =
    total > 0
      ? restoring
        ? Math.min(RESTORE_PERCENT_SHARE, Math.floor((done / total) * RESTORE_PERCENT_SHARE))
        : RESTORE_PERCENT_SHARE +
          Math.min(LOAD_PERCENT_SHARE, Math.floor((done / total) * LOAD_PERCENT_SHARE))
      : undefined;
  return {
    text,
    statusText,
    tooltip: `SharpLsp: ${text} (${name}) — click to restart`,
    ...(percent !== undefined ? { percent } : {}),
  };
}

function aggregateCounts(progress: SolutionLoadProgress): {
  done: number;
  total: number;
  restoring: boolean;
  activeProject: string | undefined;
} {
  let done = 0;
  let total = 0;
  let restoring = false;
  let activeProject: string | undefined;
  for (const lang of progress.languages.values()) {
    total += lang.total;
    done += !lang.active ? (lang.total > 0 ? lang.total : lang.done) : lang.done;
    if (lang.active && lang.phase === 'restoring') restoring = true;
    if (lang.active && lang.activeProject !== undefined) activeProject = lang.activeProject;
  }
  return { done: Math.min(done, total), total, restoring, activeProject };
}

function readStringField(record: object, key: string): string | undefined {
  const value: unknown = Reflect.get(record, key);
  return typeof value === 'string' ? value : undefined;
}

function readNumberField(record: object, key: string): number | undefined {
  const value: unknown = Reflect.get(record, key);
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

function readLanguageField(record: object): LoadProgressLanguage | undefined {
  const value = readStringField(record, 'language');
  return value === 'csharp' || value === 'fsharp' ? value : undefined;
}

function readPhaseField(record: object): LoadProgressPhase | undefined {
  const value = readStringField(record, 'phase');
  if (
    value === 'restoring' ||
    value === 'loading' ||
    value === 'loaded' ||
    value === 'ready' ||
    value === 'failed'
  ) {
    return value;
  }
  return undefined;
}
