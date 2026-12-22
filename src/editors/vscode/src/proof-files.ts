/**
 * The proof files beside each `.fsproj`/`.csproj`, shown in the Solution
 * Explorer's Proofs folder, plus generic host `VerifierInfo` parsing and file
 * matching. Extensions and manifest names come strictly from the host's
 * `VerifierInfo` (`sharplsp.lspVerify.capabilities`); discovery only reads the
 * workspace and spawns no verifier process.
 *
 * Implements [VERIFY-UI-SOLUTION-EXPLORER], [VERIFY-GENERIC-NO-IDS], [VERIFY-INVARIANTS-FOOTPRINT].
 */
import * as vscode from 'vscode';
import { type LanguageClient, State } from 'vscode-languageclient/node';
import type { verify } from '@nimblesite/lsp-profiler-ui';
import * as log from './log.js';
import { directoryOf, fileNameOf, hasExtension, isWithin, normalizePath } from './paths.js';
import { effect } from './signals.js';
import { getErrorMessage, isRecord } from './utils.js';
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

/** Minimal host `VerifierInfo` fields used to discover and match proof files generically. */
export interface ProofFileSource {
  readonly extensions?: readonly string[];
  readonly manifest_files?: readonly string[];
}

/** Collect unique sorted non-.NET file globs advertised by host verifiers. */
export function proofFilePatterns(verifiers: readonly ProofFileSource[]): readonly string[] {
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
  return [...patterns].sort();
}

/** Build a workspace file glob from host-advertised verifier extensions and manifests. */
export function buildProofFileGlob(verifiers: readonly ProofFileSource[]): string | undefined {
  const sorted = proofFilePatterns(verifiers);
  const [first] = sorted;
  if (first === undefined) return undefined;
  return sorted.length === 1 ? `**/${first}` : `**/{${sorted.join(',')}}`;
}

/** Build VS Code document filters for non-.NET proof files advertised by the host. */
export function proofDocumentFilters(
  verifiers: readonly ProofFileSource[],
): readonly vscode.DocumentFilter[] {
  const glob = buildProofFileGlob(verifiers);
  return glob === undefined ? [] : [{ scheme: 'file', pattern: glob }];
}

/** True when `filePath` matches any extension or manifest file advertised by `verifier`. */
export function verifierMatchesFile(verifier: ProofFileSource, filePath: string): boolean {
  const baseName = fileNameOf(filePath).toLowerCase();
  const extMatch = (verifier.extensions ?? []).some((rawExt) => {
    const ext = normalizeExtension(rawExt);
    return ext !== undefined && hasExtension(filePath, ext);
  });
  if (extMatch) return true;
  return (verifier.manifest_files ?? []).some((name) => name.trim().toLowerCase() === baseName);
}

/** Parse a `sharplsp.lspVerify.capabilities` response into typed `VerifierInfo` entries. */
export function parseVerifierCapabilities(raw: unknown): readonly verify.Wire.VerifierInfo[] {
  if (!isRecord(raw) || !Array.isArray(raw.verifiers)) return [];
  return raw.verifiers.flatMap((entry: unknown) => {
    const parsed = parseVerifierInfo(entry);
    return parsed === undefined ? [] : [parsed];
  });
}

/** Query `sharplsp.lspVerify.capabilities` on `client` and update `app.verifiers`. */
export async function fetchVerifierCapabilities(
  app: App,
  client: LanguageClient,
): Promise<readonly verify.Wire.VerifierInfo[]> {
  const raw: unknown = await client.sendRequest('workspace/executeCommand', {
    command: 'sharplsp.lspVerify.capabilities',
    arguments: [{}],
  });
  const verifiers = parseVerifierCapabilities(raw);
  app.verifiers.value = verifiers;
  return verifiers;
}

function parseVerifierInfo(entry: unknown): verify.Wire.VerifierInfo | undefined {
  if (!isRecord(entry)) return undefined;
  if (typeof entry.id !== 'string' || typeof entry.display_name !== 'string') return undefined;
  const caps = isRecord(entry.capabilities) ? entry.capabilities : {};
  const version = typeof entry.version === 'string' ? entry.version : undefined;
  return {
    id: entry.id,
    display_name: entry.display_name,
    summary: typeof entry.summary === 'string' ? entry.summary : '',
    extensions: toStringArray(entry.extensions),
    manifest_files: toStringArray(entry.manifest_files),
    capabilities: {
      batch_check: caps.batch_check === true,
      counterexamples: caps.counterexamples === true,
      code_generation: caps.code_generation === true,
      code_bridge: caps.code_bridge === true,
      axiom_audit: caps.axiom_audit === true,
    },
    available: entry.available === true,
    ...(version !== undefined ? { version } : {}),
    install_hint: typeof entry.install_hint === 'string' ? entry.install_hint : '',
    homepage: typeof entry.homepage === 'string' ? entry.homepage : '',
    enabled: entry.enabled === true,
  };
}

function normalizeExtension(raw: string): string | undefined {
  const trimmed = raw.trim().toLowerCase();
  if (trimmed === '' || trimmed.includes('/') || trimmed.includes('\\')) return undefined;
  return trimmed.startsWith('.') ? trimmed : `.${trimmed}`;
}

function toStringArray(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === 'string')
    : [];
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
  let activeGlob: string | undefined;
  let clientStateSub: { dispose(): void } | undefined;
  const stopWatcher = (): void => {
    activeWatcher?.dispose();
    activeWatcher = undefined;
    activeGlob = undefined;
  };
  const stopGlob = effect(() => {
    const glob = buildProofFileGlob(app.verifiers.value);
    if (glob === activeGlob) return;
    stopWatcher();
    if (glob === undefined) return;
    activeGlob = glob;
    activeWatcher = startWatcher(app, glob);
  });
  const stopClient = effect(() => {
    clientStateSub?.dispose();
    clientStateSub = undefined;
    const client = app.client.value;
    if (client === undefined || app.verifiers.peek().length > 0) return;
    const ensure = (): void => {
      if (app.verifiers.peek().length > 0) return;
      void fetchVerifierCapabilities(app, client).catch((error: unknown) => {
        log.warn(app, `proof file capability query failed: ${getErrorMessage(error)}`);
      });
    };
    clientStateSub = client.onDidChangeState((event) => {
      if (event.newState === State.Running) ensure();
    });
    if (client.state === State.Running) ensure();
  });
  return new vscode.Disposable(() => {
    stopGlob();
    stopClient();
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
