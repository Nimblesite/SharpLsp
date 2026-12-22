/**
 * The proof files beside each `.fsproj`/`.csproj`, shown in the Solution
 * Explorer's Proofs folder. Extensions and manifest names come strictly from
 * the host's `VerifierInfo` (`sharplsp.lspVerify.capabilities`); discovery only
 * reads the workspace and spawns no verifier process.
 *
 * Implements [VERIFY-UI-SOLUTION-EXPLORER], [VERIFY-GENERIC-NO-IDS], [VERIFY-INVARIANTS-FOOTPRINT].
 */
import * as vscode from 'vscode';
import { type LanguageClient, State } from 'vscode-languageclient/node';
import * as log from './log.js';
import { directoryOf, isWithin, normalizePath } from './paths.js';
import { effect } from './signals.js';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

/** Build output, package caches and hidden dot-directories never hold the user's proofs. */
const PROOF_FILE_EXCLUDE = '**/{bin,obj,node_modules,.*}/**';

/** Standard .NET source/project extensions already shown directly in Solution Explorer. */
const DOTNET_SOURCE_EXTENSIONS: readonly string[] = [
  '.cs',
  '.csx',
  '.fs',
  '.fsi',
  '.fsx',
  '.vb',
  '.csproj',
  '.fsproj',
  '.vbproj',
  '.sln',
  '.slnx',
  '.razor',
  '.cshtml',
];

/** Minimal host `VerifierInfo` fields used to discover proof files generically. */
export interface ProofFileSource {
  readonly extensions?: readonly string[];
  readonly manifest_files?: readonly string[];
}

/** Build a workspace file glob from host-advertised verifier extensions and manifests. */
export function buildProofFileGlob(verifiers: readonly ProofFileSource[]): string | undefined {
  const patterns = new Set<string>();
  for (const verifier of verifiers) {
    for (const rawExt of verifier.extensions ?? []) {
      const ext = normalizeExtension(rawExt);
      if (ext !== undefined && !DOTNET_SOURCE_EXTENSIONS.includes(ext)) patterns.add(`*${ext}`);
    }
    for (const manifest of verifier.manifest_files ?? []) {
      const trimmed = manifest.trim();
      if (trimmed !== '' && !trimmed.includes('/') && !trimmed.includes('\\')) {
        patterns.add(trimmed);
      }
    }
  }
  const sorted = [...patterns].sort();
  const [first] = sorted;
  if (first === undefined) return undefined;
  return sorted.length === 1 ? `**/${first}` : `**/{${sorted.join(',')}}`;
}

function normalizeExtension(raw: string): string | undefined {
  const trimmed = raw.trim().toLowerCase();
  if (trimmed === '' || trimmed.includes('/') || trimmed.includes('\\')) return undefined;
  return trimmed.startsWith('.') ? trimmed : `.${trimmed}`;
}

function toStringArray(value: unknown): readonly string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === 'string')
    : [];
}

function extractProofSources(raw: unknown): ProofFileSource[] {
  if (typeof raw !== 'object' || raw === null || !('verifiers' in raw)) return [];
  const entries = raw.verifiers;
  if (!Array.isArray(entries)) return [];
  return entries.flatMap((entry: unknown): ProofFileSource[] => {
    if (typeof entry !== 'object' || entry === null) return [];
    const extensions = 'extensions' in entry ? toStringArray(entry.extensions) : [];
    const manifests = 'manifest_files' in entry ? toStringArray(entry.manifest_files) : [];
    return [{ extensions, manifest_files: manifests }];
  });
}

async function refreshProofFiles(app: App, glob: string): Promise<void> {
  const uris = await vscode.workspace.findFiles(glob, PROOF_FILE_EXCLUDE);
  const next = uris.map((uri) => uri.fsPath).sort();
  const current = app.proofFiles.peek();
  const same = next.length === current.length && next.every((file, i) => file === current[i]);
  if (!same) app.proofFiles.value = next;
}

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

async function loadProofGlob(app: App, client: LanguageClient): Promise<string | undefined> {
  try {
    const raw: unknown = await client.sendRequest('workspace/executeCommand', {
      command: 'sharplsp.lspVerify.capabilities',
      arguments: [{}],
    });
    return buildProofFileGlob(extractProofSources(raw));
  } catch (error) {
    log.warn(app, `proof file capability query failed: ${getErrorMessage(error)}`);
    return undefined;
  }
}

function startWatcher(app: App, glob: string): vscode.Disposable {
  const watcher = vscode.workspace.createFileSystemWatcher(glob, false, true, false);
  const refresh = singleFlight(async () => {
    await refreshProofFiles(app, glob).catch((error: unknown) => {
      log.warn(app, `proof file discovery failed: ${getErrorMessage(error)}`);
    });
  });
  const onCreate = watcher.onDidCreate(refresh);
  const onDelete = watcher.onDidDelete(refresh);
  refresh();
  return new vscode.Disposable(() => {
    onCreate.dispose();
    onDelete.dispose();
    watcher.dispose();
  });
}

/** Keep `app.proofFiles` current using patterns advertised by the running host. */
export function watchProofFiles(app: App): vscode.Disposable {
  let activeWatcher: vscode.Disposable | undefined;
  let clientStateSub: { dispose(): void } | undefined;
  let generation = 0;
  const stopWatcher = (): void => {
    activeWatcher?.dispose();
    activeWatcher = undefined;
  };
  const syncFor = (client: LanguageClient, runId: number): void => {
    void loadProofGlob(app, client).then((glob) => {
      if (runId !== generation || glob === undefined) return;
      stopWatcher();
      activeWatcher = startWatcher(app, glob);
    });
  };
  const stopEffect = effect(() => {
    generation += 1;
    clientStateSub?.dispose();
    clientStateSub = undefined;
    stopWatcher();
    const client = app.client.value;
    if (client === undefined) return;
    const runId = generation;
    clientStateSub = client.onDidChangeState((event) => {
      if (event.newState === State.Running) syncFor(client, runId);
    });
    if (client.state === State.Running) syncFor(client, runId);
  });
  return new vscode.Disposable(() => {
    generation += 1;
    stopEffect();
    clientStateSub?.dispose();
    stopWatcher();
  });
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
