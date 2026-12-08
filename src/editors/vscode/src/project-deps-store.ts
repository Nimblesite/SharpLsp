/**
 * Reactive project-dependencies store.
 *
 * Single source of truth for what packages / project references each csproj
 * or fsproj contains. File watchers handle normal on-disk changes; an mtime
 * guard catches missed watcher events for tracked files outside the workspace.
 * The Signal notifies every consumer (solution tree, NuGet panel, future
 * surfaces) without manual refresh.
 */

import * as fs from 'node:fs';
import { directoryOf, fileNameOf, isProjectFile, resolvePath } from './paths';
import * as vscode from 'vscode';
import * as deps from './dependencies.js';
import * as log from './log.js';
import { Signal } from './signals.js';
import { getErrorMessage } from './utils.js';

const WATCH_GLOB = '**/{*.csproj,*.fsproj,Directory.Packages.props}';
const DEBOUNCE_MS = 150;
const MTIME_GUARD_MS = 250;

/** Per-project parsed dependencies, keyed by absolute project path. */
export const projectDependencies = new Signal<Map<string, deps.ProjectDependencies>>(new Map());

interface WatchScope {
  readonly watcher: vscode.Disposable;
  readonly timer: NodeJS.Timeout;
  readonly pending: Map<string, NodeJS.Timeout>;
  readonly projectWatchers: Map<string, vscode.Disposable>;
  checkingMtimes: boolean;
}

const scope = new Signal<WatchScope | undefined>(undefined);
/** Input timestamp associated with each parsed project snapshot. */
const projectMtimes = new Signal(new Map<string, number>());
const manualOwner = Symbol();
const projectOwners = new Signal<ReadonlyMap<symbol, ReadonlySet<string>>>(new Map());

/** Start watching project files and populate the signal. Idempotent. */
export function initProjectDepsStore(context: vscode.ExtensionContext): void {
  if (scope.peek() !== undefined) return;
  const watcher = vscode.workspace.createFileSystemWatcher(WATCH_GLOB);
  const running: WatchScope = {
    watcher: vscode.Disposable.from(watcher, ...followProjectFiles(watcher)),
    timer: setInterval(checkTrackedProjectMtimes, MTIME_GUARD_MS),
    pending: new Map(),
    projectWatchers: new Map(),
    checkingMtimes: false,
  };
  scope.value = running;
  context.subscriptions.push(
    new vscode.Disposable(() => {
      stopWatching(running);
    }),
  );
  log.traceInfo(`project-deps-store: watching ${WATCH_GLOB}`);
  for (const projectPath of projectDependencies.value.keys()) ensureProjectWatcher(projectPath);
}

/**
 * Batch-track all project paths of a solution in ONE signal publish, preventing
 * O(N^2) cascading tree rebuilds on large solutions ([SE-LOADING-FEEDBACK]).
 */
export function ensureAllTracked(projectPaths: readonly string[]): void {
  const previous = projectOwners.peek().get(manualOwner);
  setTrackedProjects(manualOwner, [...(previous ?? []), ...projectPaths]);
}

/** Replace a consumer's projects and release resources for those with no remaining owner. */
export function setTrackedProjects(owner: symbol, projectPaths: readonly string[]): void {
  const owners = new Map(projectOwners.peek());
  if (projectPaths.length === 0) owners.delete(owner);
  else owners.set(owner, new Set(projectPaths.map((file) => resolvePath(file))));
  projectOwners.value = owners;
  reconcileProjects(new Set([...owners.values()].flatMap((paths) => [...paths])));
}

function reconcileProjects(wanted: ReadonlySet<string>): void {
  const current = projectDependencies.peek();
  let next: Map<string, deps.ProjectDependencies> | undefined;
  for (const tracked of current.keys()) {
    if (wanted.has(tracked)) continue;
    disposeProjectResources(tracked);
    projectMtimes.peek().delete(tracked);
    next ??= new Map(current);
    next.delete(tracked);
  }
  for (const absolute of wanted) {
    ensureProjectWatcher(absolute);
    if (current.has(absolute)) continue;
    next ??= new Map(current);
    next.set(absolute, deps.parseProjectDependencies(absolute));
    updateProjectMtime(absolute);
  }
  if (next !== undefined) projectDependencies.value = next;
}

/**
 * Register a project path so its dependencies are tracked. Synchronously
 * returns the current snapshot (parsing on first call). Callers reading
 * `projectDependencies.value.get(path)` after this will see fresh data.
 */
export function ensureTracked(projectPath: string): deps.ProjectDependencies {
  const absolute = resolvePath(projectPath);
  ensureAllTracked([absolute]);
  return projectDependencies.peek().get(absolute) ?? deps.parseProjectDependencies(absolute);
}

/** Synchronously refresh an already-tracked project from disk. */
export function refreshTracked(projectPath: string): deps.ProjectDependencies | undefined {
  const absolute = resolvePath(projectPath);
  if (!projectDependencies.value.has(absolute)) return undefined;
  const mtime = readMtime(absolute);
  if (mtime === undefined) {
    remove(absolute);
    return undefined;
  }

  const parsed = deps.parseProjectDependencies(absolute);
  projectMtimes.peek().set(absolute, mtime);
  const existing = projectDependencies.value.get(absolute);
  if (existing !== undefined && dependenciesEqual(existing, parsed)) return parsed;
  publish(absolute, parsed, 'refreshed');
  return parsed;
}

function stopWatching(running: WatchScope): void {
  if (scope.peek() !== running) return;
  scope.value = undefined;
  clearInterval(running.timer);
  running.watcher.dispose();
  for (const disposable of running.projectWatchers.values()) disposable.dispose();
  for (const timer of running.pending.values()) clearTimeout(timer);
  running.projectWatchers.clear();
  running.pending.clear();
}

function ensureProjectWatcher(projectPath: string): void {
  const running = scope.peek();
  if (running === undefined || running.projectWatchers.has(projectPath)) return;
  // Projects inside workspace folders are already covered by the single global
  // WATCH_GLOB watcher + async mtimeGuard; skipping per-project FSWatchers avoids
  // leaking 100+ OS file descriptors on large solutions.
  if (vscode.workspace.getWorkspaceFolder(vscode.Uri.file(projectPath)) !== undefined) return;
  const projectWatcher = vscode.workspace.createFileSystemWatcher(
    new vscode.RelativePattern(directoryOf(projectPath), fileNameOf(projectPath)),
  );
  const nodeWatcher = watchTrackedProjectWithNode(projectPath);
  const subscription = vscode.Disposable.from(
    projectWatcher,
    ...followProjectFiles(projectWatcher),
    ...(nodeWatcher !== undefined ? [nodeWatcher] : []),
  );
  running.projectWatchers.set(projectPath, subscription);
  log.traceInfo(`project-deps-store: watching tracked project ${projectPath}`);
}

function watchTrackedProjectWithNode(projectPath: string): vscode.Disposable | undefined {
  try {
    const nodeWatcher = fs.watch(projectPath, { persistent: false }, () => {
      handleTrackedFileEvent(projectPath);
    });
    // FSWatcher emits async 'error' events (e.g. EPERM on Windows when the
    // watched file's directory tree is deleted). Without a listener Node
    // re-raises them as uncaught exceptions and crashes the extension host
    // ([VSCODE-REACTIVITY-WATCHERS]). Close the watcher and treat it like a
    // delete: re-evaluate the file and untrack it when gone.
    nodeWatcher.on('error', (err: Error) => {
      log.traceInfo(`project-deps-store: node watcher error for ${projectPath}: ${err.message}`);
      nodeWatcher.close();
      handleTrackedFileEvent(projectPath);
    });
    return new vscode.Disposable(() => {
      nodeWatcher.close();
    });
  } catch (err: unknown) {
    const msg = getErrorMessage(err);
    log.traceInfo(`project-deps-store: node watcher unavailable for ${projectPath}: ${msg}`);
    return undefined;
  }
}

function handleTrackedFileEvent(projectPath: string): void {
  if (fs.existsSync(projectPath)) {
    schedule(projectPath);
  } else {
    remove(projectPath);
  }
}

/** Force a rescan of every tracked project path. Used after install/uninstall. */
export function rescanAll(): void {
  const next = new Map<string, deps.ProjectDependencies>();
  for (const projectPath of projectDependencies.value.keys()) {
    next.set(projectPath, deps.parseProjectDependencies(projectPath));
    updateProjectMtime(projectPath);
  }
  projectDependencies.value = next;
}

function checkTrackedProjectMtimes(): void {
  const running = scope.peek();
  if (running === undefined || running.checkingMtimes) return;
  const projects = projectDependencies.peek();
  if (projects.size === 0) return;
  running.checkingMtimes = true;
  void Promise.all(
    [...projects].map(async ([projectPath, snapshot]) => {
      await checkProjectMtime(running, projectPath, snapshot);
    }),
  ).finally(() => {
    running.checkingMtimes = false;
  });
}

async function checkProjectMtime(
  running: WatchScope,
  projectPath: string,
  snapshot: deps.ProjectDependencies,
): Promise<void> {
  const current = await readMtimeAsync(projectPath);
  if (scope.peek() !== running || projectDependencies.peek().get(projectPath) !== snapshot) return;
  if (current === undefined) {
    remove(projectPath);
    return;
  }
  if (projectMtimes.peek().get(projectPath) !== current && !running.pending.has(projectPath)) {
    schedule(projectPath);
  }
}

async function readMtimeAsync(projectPath: string): Promise<number | undefined> {
  try {
    const stats = await fs.promises.stat(projectPath);
    return stats.mtimeMs;
  } catch {
    return undefined;
  }
}

function readMtime(projectPath: string): number | undefined {
  try {
    return fs.statSync(projectPath).mtimeMs;
  } catch {
    return undefined;
  }
}

function updateProjectMtime(projectPath: string): void {
  const mtime = readMtime(projectPath);
  const mtimes = projectMtimes.peek();
  if (mtime === undefined) {
    mtimes.delete(projectPath);
  } else {
    mtimes.set(projectPath, mtime);
  }
}

/** Rescan on change or create, forget on delete — the one reaction every project watcher has. */
function followProjectFiles(projectWatcher: vscode.FileSystemWatcher): vscode.Disposable[] {
  const rescanPath = (uri: vscode.Uri): void => {
    schedule(uri.fsPath);
  };
  return [
    projectWatcher.onDidChange(rescanPath),
    projectWatcher.onDidCreate(rescanPath),
    projectWatcher.onDidDelete((uri) => {
      remove(uri.fsPath);
    }),
  ];
}

function dependenciesEqual(
  left: deps.ProjectDependencies,
  right: deps.ProjectDependencies,
): boolean {
  return (
    packagesEqual(left.nugetPackages, right.nugetPackages) &&
    projectReferencesEqual(left.projectReferences, right.projectReferences)
  );
}

/** Same length and pairwise `same`, in order. */
function sameList<T>(
  left: readonly T[],
  right: readonly T[],
  same: (a: T, b: T) => boolean,
): boolean {
  return (
    left.length === right.length &&
    left.every((item, index) => {
      const other = right[index];
      return other !== undefined && same(item, other);
    })
  );
}

function packagesEqual(left: deps.NuGetPackage[], right: deps.NuGetPackage[]): boolean {
  return sameList(left, right, (a, b) => a.name === b.name && a.version === b.version);
}

function projectReferencesEqual(
  left: deps.ProjectReference[],
  right: deps.ProjectReference[],
): boolean {
  return sameList(left, right, (a, b) => a.name === b.name && a.includePath === b.includePath);
}

function schedule(filePath: string): void {
  const running = scope.peek();
  if (running === undefined) return;
  const { pending } = running;
  const existing = pending.get(filePath);
  if (existing !== undefined) clearTimeout(existing);
  pending.set(
    filePath,
    setTimeout(() => {
      pending.delete(filePath);
      if (scope.peek() === running) rescan(filePath);
    }, DEBOUNCE_MS),
  );
}

function rescan(filePath: string): void {
  if (isProjectFile(filePath)) {
    rescanOne(filePath);
    return;
  }
  // Directory.Packages.props affects every tracked project — rescan all.
  log.traceInfo(`project-deps-store: Directory.Packages.props changed, rescanning all`);
  rescanAll();
}

function rescanOne(projectPath: string): void {
  const absolute = resolvePath(projectPath);
  if (!projectDependencies.value.has(absolute)) return;
  const parsed = deps.parseProjectDependencies(absolute);
  updateProjectMtime(absolute);
  publish(absolute, parsed, 'rescanned');
}

/** Replace one project's entry in the signal, notifying every consumer. */
function publish(absolute: string, parsed: deps.ProjectDependencies, verb: string): void {
  const next = new Map(projectDependencies.value);
  next.set(absolute, parsed);
  projectDependencies.value = next;
  log.traceInfo(
    `project-deps-store: ${verb} ${absolute} (${parsed.nugetPackages.length.toString()} packages)`,
  );
}

function remove(filePath: string): void {
  const absolute = resolvePath(filePath);
  disposeProjectResources(absolute);
  if (!projectDependencies.value.has(absolute)) return;
  forgetDeletedProject(absolute);
  const next = new Map(projectDependencies.value);
  next.delete(absolute);
  projectMtimes.peek().delete(absolute);
  projectDependencies.value = next;
  log.traceInfo(`project-deps-store: removed ${absolute}`);
}

function forgetDeletedProject(absolute: string): void {
  const owners = new Map(projectOwners.peek());
  for (const [owner, paths] of owners) {
    if (!paths.has(absolute)) continue;
    const remaining = new Set(paths);
    remaining.delete(absolute);
    if (remaining.size === 0) owners.delete(owner);
    else owners.set(owner, remaining);
  }
  projectOwners.value = owners;
}

function disposeProjectResources(absolute: string): void {
  const running = scope.peek();
  if (running === undefined) return;
  const { projectWatchers, pending } = running;
  const activeWatcher = projectWatchers.get(absolute);
  if (activeWatcher !== undefined) {
    activeWatcher.dispose();
    projectWatchers.delete(absolute);
  }
  const timer = pending.get(absolute);
  if (timer !== undefined) {
    clearTimeout(timer);
    pending.delete(absolute);
  }
}

/** Test-only: tear down the watcher so test suites can start fresh. */
export function resetForTests(): void {
  const running = scope.peek();
  if (running !== undefined) stopWatching(running);
  projectMtimes.peek().clear();
  projectOwners.value = new Map();
  // A signal publishes on every assignment of a NEW Map, so an already-empty
  // store is left holding the map it has rather than waking every observer
  // for a change that changes nothing ([VSCODE-REACTIVITY]).
  if (projectDependencies.value.size > 0) projectDependencies.value = new Map();
}
