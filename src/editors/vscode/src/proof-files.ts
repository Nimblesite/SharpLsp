/**
 * The proof files beside each `.fsproj`/`.csproj`, shown in the Solution
 * Explorer's Proofs folder. Discovery only reads the workspace: it starts no
 * process and writes no file ([VERIFY-INVARIANTS-FOOTPRINT]).
 *
 * Implements [VERIFY-UI-SOLUTION-EXPLORER].
 */
import * as vscode from 'vscode';
import * as log from './log.js';
import { directoryOf, isWithin, normalizePath } from './paths.js';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

/** Muro books, Lean proofs and the .NET bridge manifests ([VERIFY-ECOSYSTEM]). */
export const PROOF_FILE_GLOB =
  '**/{*.muro,*.lean,leantesting.json,laws-manifest.json,verified.json}';

/** Build output, package caches and Lean's own build tree never hold the user's proofs. */
const PROOF_FILE_EXCLUDE = '**/{bin,obj,node_modules,.lake,.git}/**';

/**
 * Re-read the workspace's proof files into `app.proofFiles`, sorted. An
 * unchanged list keeps its identity, so the Solution Explorer does not rebuild.
 */
async function refreshProofFiles(app: App): Promise<void> {
  const uris = await vscode.workspace.findFiles(PROOF_FILE_GLOB, PROOF_FILE_EXCLUDE);
  const next = uris.map((uri) => uri.fsPath).sort();
  const current = app.proofFiles.peek();
  const same = next.length === current.length && next.every((file, i) => file === current[i]);
  if (!same) app.proofFiles.value = next;
}

/**
 * Run `task` with at most one in flight: a call while it runs queues exactly
 * one rerun, so a burst of events costs two scans and the last result is
 * always from a scan that started after the last event.
 */
function singleFlight(task: () => Promise<void>): () => void {
  const flight = { running: false, again: false };
  const run = (): void => {
    if (flight.running) {
      flight.again = true;
      return;
    }
    flight.running = true;
    void task().finally(() => {
      flight.running = false;
      if (flight.again) {
        flight.again = false;
        run();
      }
    });
  };
  return run;
}

/** Keep `app.proofFiles` current as proof files are created and deleted. */
export function watchProofFiles(app: App): vscode.Disposable {
  const watcher = vscode.workspace.createFileSystemWatcher(PROOF_FILE_GLOB, false, true, false);
  const refresh = singleFlight(async () => {
    await refreshProofFiles(app).catch((error: unknown) => {
      log.warn(app, `proof file discovery failed: ${getErrorMessage(error)}`);
    });
  });
  const subscriptions = [watcher.onDidCreate(refresh), watcher.onDidDelete(refresh)];
  refresh();
  return vscode.Disposable.from(watcher, ...subscriptions);
}

/**
 * The proof files `projectPath` owns: those under its directory and under no
 * deeper project's directory, so a nested test project keeps its own proofs.
 */
export function proofFilesOf(
  projectPath: string,
  projectPaths: readonly string[],
  files: readonly string[],
): string[] {
  const home = normalizePath(directoryOf(projectPath));
  const dirs = projectPaths.map((path) => directoryOf(path));
  const ownerOf = (file: string): string | undefined =>
    dirs
      .filter((dir) => isWithin(file, dir))
      .map(normalizePath)
      .sort((a, b) => b.length - a.length)[0];
  return files.filter((file) => ownerOf(file) === home);
}

/** Proof files under `solutionPath`'s folder not owned by any project (e.g. root `proofs/`). */
export function solutionProofFilesOf(
  solutionPath: string,
  projectPaths: readonly string[],
  files: readonly string[],
): string[] {
  const solutionDir = directoryOf(solutionPath);
  const projectDirs = projectPaths.map((path) => directoryOf(path));
  return files.filter(
    (file) =>
      isWithin(file, solutionDir) && !projectDirs.some((projectDir) => isWithin(file, projectDir)),
  );
}
