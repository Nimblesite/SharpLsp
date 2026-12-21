/**
 * Choosing and loading the solution the Solution Explorer and the LSP server
 * work from, and the debounced tree refresh that follows source or solution
 * file changes. Implements [SE-SOLUTION] and [SE-LOADING-FEEDBACK].
 */
import * as fs from 'node:fs';
import { Disposable, type ExtensionContext, type Memento, Uri, window, workspace } from 'vscode';
import { type LanguageClient } from 'vscode-languageclient/node';
import { type LoadProgressLanguage } from './load-progress.js';
import * as log from './log.js';
import { hasExtension, isAbsolutePath, joinPath } from './paths';
import * as solution from './solution.js';
import * as sharedState from './state.js';
import { type SolutionExplorerProvider } from './tree.js';
import { getErrorMessage, isRecord } from './utils.js';
import type { App } from './app.js';

/** The live client and explorer the loader drives; either may not exist yet. */
export interface SolutionLoaderDeps {
  readonly client: () => LanguageClient | undefined;
  readonly explorer: () => SolutionExplorerProvider | undefined;
  /** Per-workspace storage that outlives a window reload; absent until activation. */
  readonly memory?: Memento | undefined;
}

/** Solution selection and loading bound to one extension activation. */
export interface SolutionLoader {
  /** Reopen the remembered solution, else select one (auto or user-picked) and load it. */
  readonly selectAndLoad: () => Promise<void>;
  /** Always ask which solution to load: the user is switching on purpose. */
  readonly pickAndLoad: () => Promise<void>;
  /** Load a solution into the explorer tree AND the LSP sidecar. */
  readonly load: (selected: solution.SolutionSelection) => Promise<void>;
  /** Open a solution from a path, Uri, or file picker when invoked with no argument (#621). */
  readonly open: (target?: unknown) => Promise<void>;
  /** Re-fetch workspace symbols when source or solution files change. */
  readonly wireRefresh: (context: ExtensionContext) => void;
}

const REFRESH_DEBOUNCE_MS = 1_000;
const RELEVANT_LANGUAGES: ReadonlySet<string> = new Set(['csharp', 'fsharp']);
const STRUCTURE_FILE_GLOB = '**/*.{sln,slnx,csproj,fsproj}';
/** The workspace-storage key holding the solution last loaded in this workspace. */
const REMEMBERED_SOLUTION = 'sharplsp.solution';

/** The remembered solution path while its file still exists; a deleted one is forgotten. */
export function rememberedSolutionPath(memory: Memento | undefined): string | undefined {
  const stored = memory?.get<string>(REMEMBERED_SOLUTION);
  if (stored === undefined || !fs.existsSync(stored)) return undefined;
  return stored;
}

/** Build `initializationOptions` so the host opens the known solution directly at startup ([PERF-PROGRESSIVE-LOAD]) with the editor's explicit `[verify]` layer ([VERIFY-CONFIG]), `[server]` logging mode (#564), and workspace trust ([VERIFY-INVARIANTS-SAFETY]). */
export function buildInitializationOptions(
  templateExts: readonly string[],
  solutionPath: string | undefined,
  verify: Readonly<Record<string, unknown>> = {},
  workspaceTrusted?: boolean,
  logLevel?: string,
  activeFile?: string,
): Record<string, unknown> {
  const sharplsp = {
    ...(templateExts.length > 0 ? { templates: { extensions: [...templateExts] } } : {}),
    ...(Object.keys(verify).length > 0 ? { verify } : {}),
    ...(logLevel !== undefined ? { server: { log_level: logLevel } } : {}),
  };
  return {
    solutionPicker: true,
    ...(workspaceTrusted !== undefined ? { workspaceTrusted } : {}),
    ...(solutionPath !== undefined ? { solutionPath } : {}),
    ...(activeFile !== undefined ? { activeFile } : {}),
    ...(Object.keys(sharplsp).length > 0 ? { sharplsp } : {}),
  };
}

/**
 * `didChangeConfiguration` settings for a Workspace Trust grant: trust plus the same
 * `sharplsp` layer the host started with, since the host replaces its whole client layer
 * with whatever arrives ([VERIFY-INVARIANTS-SAFETY], [VERIFY-CONFIG]).
 */
export function trustGrantSettings(
  initializationOptions: Readonly<Record<string, unknown>>,
): Record<string, unknown> {
  return { workspaceTrusted: true, sharplsp: initializationOptions.sharplsp ?? {} };
}

/** Configured editor `csharp.solution_path`, else remembered workspace solution, else sole root solution. */
export function resolveInitialSolutionPath(memory: Memento | undefined): string | undefined {
  const configuredPath = workspace.getConfiguration('sharplsp').get<string>('csharp.solution_path');
  if (configuredPath !== undefined && configuredPath.trim().length > 0) {
    const root = workspace.workspaceFolders?.[0]?.uri.fsPath;
    const candidate = isAbsolutePath(configuredPath)
      ? configuredPath
      : root !== undefined
        ? joinPath(root, configuredPath)
        : undefined;
    if (candidate !== undefined && fs.existsSync(candidate)) return candidate;
  }
  const rememberedPath = rememberedSolutionPath(memory);
  if (rememberedPath !== undefined) return rememberedPath;
  const root = workspace.workspaceFolders?.[0]?.uri.fsPath;
  return root !== undefined ? soleSolutionInDirectory(root) : undefined;
}

/** Sole `.sln`/`.slnx` directly in `dir`, so a single-solution workspace opens before `didOpen`. */
export function soleSolutionInDirectory(dir: string): string | undefined {
  try {
    const matches = fs
      .readdirSync(dir, { withFileTypes: true })
      .filter((entry) => entry.isFile() && hasExtension(entry.name, '.sln', '.slnx'));
    return matches.length === 1 && matches[0] !== undefined
      ? joinPath(dir, matches[0].name)
      : undefined;
  } catch {
    return undefined;
  }
}

/** The remembered solution selection while its file still exists. */
function remembered(memory: Memento | undefined): solution.SolutionSelection | undefined {
  const stored = rememberedSolutionPath(memory);
  return stored === undefined ? undefined : solution.toSolutionSelections([stored])[0];
}

/** The configured solution; a server that cannot answer leaves the choice open. */
async function configured(
  app: App,
  client: LanguageClient | undefined,
): Promise<solution.SolutionSelection | undefined> {
  try {
    return await solution.configuredSolution(app, client);
  } catch (err: unknown) {
    log.warn(app, `Configured solution not read: ${getErrorMessage(err)}`);
    return undefined;
  }
}

/** Build the loader; centralized selection generations make a superseded pick a no-op. */
export function solutionLoader(app: App, deps: SolutionLoaderDeps): SolutionLoader {
  const isCurrent = (started: number, initialSolution: string | undefined): boolean =>
    started === app.selectionGeneration.peek() && app.solutionPath.value === initialSolution;

  const scheduleRefresh = (reason: string): void => {
    log.traceInfo(app, reason);
    sharedState.scheduleWorkspaceRefresh(app, REFRESH_DEBOUNCE_MS);
  };

  const load = async (selected: solution.SolutionSelection): Promise<void> => {
    const token = sharedState.nextSelectionGeneration(app);
    const stillSelected = (): boolean => token === app.selectionGeneration.peek();
    log.info(app, `Loading solution: ${selected.path}`);
    sharedState.prepareSolutionSwitch(app, selected.path);
    const phase = sharedState.beginLoading(app, selected.path);
    // `finally`, never a trailing statement: a throw out of the explorer load
    // would otherwise leave the phase set forever ([SE-LOADING-FEEDBACK]).
    try {
      await reloadSidecars(app, deps.client(), selected.path, token);
      if (!stillSelected()) return;
      await deps.explorer()?.loadSolution(selected.path);
      if (!stillSelected()) return;
      await deps.memory?.update(REMEMBERED_SOLUTION, selected.path);
    } finally {
      sharedState.endLoadPhase(app, phase);
    }
  };

  // `csharp.solution_path` settles the choice, then what this workspace last
  // loaded; only a workspace with neither is asked.
  // [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]
  const selectAndLoad = async (): Promise<void> => {
    const started = app.selectionGeneration.peek();
    const initialSolution = app.solutionPath.peek();
    const setting = await configured(app, deps.client());
    if (!isCurrent(started, initialSolution)) return;
    const known = setting ?? remembered(deps.memory);
    if (known === undefined) {
      await pickAndLoad();
      return;
    }
    log.info(app, `Opening the configured or remembered solution: ${known.path}`);
    await load(known);
  };

  const pickAndLoad = async (): Promise<void> => {
    const started = sharedState.nextSelectionGeneration(app);
    const initialSolution = app.solutionPath.value;
    // [SE-LOADING-FEEDBACK]: `wireLoadProgressBar` drives VS Code's native
    // view-title progress bar reactively from `loadPhase` and `loadProgress`.
    const solutions = await discoverSolutions(app);
    if (!isCurrent(started, initialSolution) || solutions.length === 0) return;
    const picked =
      solutions.length === 1 ? solutions[0] : await solution.promptUserSelection(app, solutions);
    if (!isCurrent(started, initialSolution)) return;
    if (picked !== undefined) {
      await load(picked);
      return;
    }
    // User dismissed the QuickPick — show solutions as buttons in the tree.
    deps.explorer()?.showSolutionPicker(solutions);
  };

  const wireRefresh = (context: ExtensionContext): void => {
    context.subscriptions.push(
      workspace.onDidChangeTextDocument((event) => {
        if (!RELEVANT_LANGUAGES.has(event.document.languageId)) return;
        if (event.contentChanges.length === 0) return;
        log.traceInfo(app, `Scheduling document symbol refresh: ${event.document.uri.fsPath}`);
        sharedState.scheduleDocumentRefresh(app, event.document.uri.fsPath, REFRESH_DEBOUNCE_MS);
      }),
    );
    const stopRefresh = app.refreshRevision.subscribe(() => {
      log.traceInfo(app, 'Debounced tree refresh triggered');
      void sharedState.refreshPendingChanges(app);
    });
    const structureWatcher = workspace.createFileSystemWatcher(STRUCTURE_FILE_GLOB);
    const onStructureFile = (uri: { readonly fsPath: string }): void => {
      scheduleRefresh(`Solution or project file changed: ${uri.fsPath}`);
    };
    context.subscriptions.push(
      new Disposable(stopRefresh),
      structureWatcher,
      structureWatcher.onDidChange(onStructureFile),
      structureWatcher.onDidCreate(onStructureFile),
      structureWatcher.onDidDelete(onStructureFile),
    );
    log.traceInfo(app, `Solution/project file watcher active: ${STRUCTURE_FILE_GLOB}`);
  };

  const open = async (target?: unknown): Promise<void> => {
    const resolved = (await resolveSolutionTarget(target)) ?? undefined;
    if (resolved === undefined) return;
    await load(resolved);
  };

  return { selectAndLoad, pickAndLoad, load, open, wireRefresh };
}

/** Resolve a command argument (path, Uri) or ask the user for a .sln/.slnx file (#621). */
async function resolveSolutionTarget(
  target: unknown,
): Promise<solution.SolutionSelection | undefined> {
  const direct = extractSolutionPath(target);
  if (direct !== undefined) return solution.toSolutionSelections([direct])[0];
  const picked = await window.showOpenDialog({
    canSelectFiles: true,
    canSelectFolders: false,
    canSelectMany: false,
    filters: { 'Solution Files': ['sln', 'slnx'] },
    openLabel: 'Open Solution',
  });
  const file = picked?.[0]?.fsPath;
  return file !== undefined && file.length > 0
    ? solution.toSolutionSelections([file])[0]
    : undefined;
}

/** Extract a non-empty solution path from a string or Uri command argument. */
function extractSolutionPath(target: unknown): string | undefined {
  if (typeof target === 'string' && target.trim().length > 0) return target;
  if (target instanceof Uri && target.fsPath.trim().length > 0) return target.fsPath;
  return undefined;
}

/** Scan the workspace; a failed scan must still clear the discovery phase. */
async function discoverSolutions(app: App): Promise<readonly solution.SolutionSelection[]> {
  const phase = sharedState.beginDiscovery(app);
  try {
    return await solution.findSolutions();
  } finally {
    sharedState.endLoadPhase(app, phase);
  }
}

/**
 * Tell the LSP server to reload sidecars with this specific solution. Without
 * it the sidecar uses the workspace root and may pick the wrong solution when
 * several exist — breaking hover, definition, etc.
 */
function parseExpectedLanguages(reply: unknown): readonly LoadProgressLanguage[] | undefined {
  if (!isRecord(reply) || !Array.isArray(reply.languages)) return undefined;
  return reply.languages.filter(
    (entry): entry is LoadProgressLanguage => entry === 'csharp' || entry === 'fsharp',
  );
}

async function reloadSidecars(
  app: App,
  client: LanguageClient | undefined,
  path: string,
  loadId: number,
): Promise<void> {
  if (client === undefined) return;
  const stillActive = (): boolean => loadId === app.activeLoadId.peek();
  sharedState.markSidecarLoadPending(app, undefined, loadId);
  try {
    const reply: unknown = await client.sendRequest('sharplsp/loadSolution', {
      solutionPath: path,
      loadId,
    });
    const expected = parseExpectedLanguages(reply);
    if (stillActive() && expected !== undefined) {
      sharedState.reconcilePendingLoadLanguages(app, expected);
    }
  } catch (err: unknown) {
    if (stillActive()) sharedState.clearLoadProgress(app);
    log.error(app, `sharplsp/loadSolution failed: ${getErrorMessage(err)}`);
  }
}
