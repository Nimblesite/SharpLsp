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
import { guardFolders } from './folder-guard.js';
import * as log from './log.js';
import {
  directoryOf,
  fileNameOf,
  hasExtension,
  isProjectFile,
  isWithin,
  normalizePath,
  sameFileName,
  samePath,
} from './paths.js';
import { effect } from './signals.js';
import { getErrorMessage, isRecord } from './utils.js';
import type { App } from './app.js';

/** Build output, package caches and hidden dot-directories never hold the user's proofs. */
const PROOF_FILE_EXCLUDE = '**/{bin,obj,node_modules,.*}/**';

/** The same folders in a path below the workspace. */
const EXCLUDED_FOLDER = /(^|\/)(bin|obj|node_modules|\.[^/]*)(\/|$)/u;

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

/** What choosing a system whose tool is missing leads to, in the host's words ([VERIFY-INSTALL]). */
const INSTALL_OFFERS = ['automatic', 'manual', 'unsupported'] as const;

/** A system as the host lists it, with what happens when its tool is missing. */
export interface ListedVerifier extends verify.Wire.VerifierInfo {
  readonly install?: (typeof INSTALL_OFFERS)[number];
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
  const baseName = fileNameOf(filePath);
  const extMatch = (verifier.extensions ?? []).some((rawExt) => {
    const ext = normalizeExtension(rawExt);
    return ext !== undefined && hasExtension(filePath, ext);
  });
  if (extMatch) return true;
  return (verifier.manifest_files ?? []).some((name) => sameFileName(name.trim(), baseName));
}

/**
 * Show a proof beside the code, in the column that already shows one: proofs opened one
 * after another never pile up columns. Implements [VERIFY-UI-WIZARD].
 */
export async function openProof(app: App, filePath: string, line = 0): Promise<void> {
  const document = await vscode.workspace.openTextDocument(vscode.Uri.file(filePath));
  const start = new vscode.Position(Math.min(line, Math.max(0, document.lineCount - 1)), 0);
  await vscode.window.showTextDocument(document, {
    viewColumn: proofColumn(app) ?? vscode.ViewColumn.Beside,
    selection: new vscode.Range(start, start),
  });
}

/** The first column with a proof in any of its tabs. */
function proofColumn(app: App): vscode.ViewColumn | undefined {
  const verifiers = app.verifiers.peek();
  const showsProof = ({ input }: vscode.Tab): boolean =>
    input instanceof vscode.TabInputText &&
    verifiers.some((verifier) => verifierMatchesFile(verifier, input.uri.fsPath));
  return vscode.window.tabGroups.all.find(({ tabs }) => tabs.some(showsProof))?.viewColumn;
}

/** Parse a `sharplsp.lspVerify.capabilities` response into typed `VerifierInfo` entries. */
export function parseVerifierCapabilities(raw: unknown): readonly ListedVerifier[] {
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
): Promise<readonly ListedVerifier[]> {
  const raw: unknown = await client.sendRequest('workspace/executeCommand', {
    command: 'sharplsp.lspVerify.capabilities',
    arguments: [{}],
  });
  if (app.client.peek() !== client || client.state === State.Stopped) return [];
  const verifiers = parseVerifierCapabilities(raw);
  // An unchanged answer rebuilds no watcher and scans nothing again.
  const same = JSON.stringify(verifiers) === JSON.stringify(app.verifiers.peek());
  if (!same) app.verifiers.value = verifiers;
  return verifiers;
}

function parseVerifierInfo(entry: unknown): ListedVerifier | undefined {
  if (!isRecord(entry)) return undefined;
  if (typeof entry.id !== 'string' || typeof entry.display_name !== 'string') return undefined;
  const caps = isRecord(entry.capabilities) ? entry.capabilities : {};
  const version = typeof entry.version === 'string' ? entry.version : undefined;
  const install = INSTALL_OFFERS.find((offer) => offer === entry.install);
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
    ...(install !== undefined ? { install } : {}),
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

async function refreshProofFiles(
  app: App,
  glob: string,
  token: vscode.CancellationToken,
): Promise<void> {
  const uris = await vscode.workspace.findFiles(glob, PROOF_FILE_EXCLUDE, undefined, token);
  if (token.isCancellationRequested) return;
  const next = uris.map((uri) => uri.fsPath).sort();
  const current = app.proofFiles.peek();
  const same = next.length === current.length && next.every((file, i) => file === current[i]);
  if (!same) app.proofFiles.value = next;
}

/** A newer filesystem event or a verifier change cancels the previous scan. */
export function watchProofFiles(app: App): vscode.Disposable {
  const stop = effect(() => {
    const verifiers = app.verifiers.value;
    const glob = buildProofFileGlob(verifiers);
    if (glob === undefined) {
      app.proofFiles.value = [];
      return;
    }
    // `**/*`, not `glob`: a folder that comes or goes whole is announced as one folder.
    const watcher = vscode.workspace.createFileSystemWatcher('**/*', false, true, false);
    const refresh = watchProofChanges(app, glob, verifiers, watcher);
    return () => {
      refresh.dispose();
      watcher.dispose();
    };
  });
  return new vscode.Disposable(stop);
}

function cancelProofScan(app: App): void {
  const scan = app.proofScan.peek();
  app.proofScan.value = undefined;
  scan?.cancel();
  scan?.dispose();
}

function matchesAnyVerifier(verifiers: readonly ProofFileSource[], filePath: string): boolean {
  return verifiers.some((verifier) => verifierMatchesFile(verifier, filePath));
}

function affectsTrackedProofs(app: App, deletedPath: string): boolean {
  return app.proofFiles
    .peek()
    .some((file) => samePath(file, deletedPath) || isWithin(file, deletedPath));
}

function watchProofChanges(
  app: App,
  glob: string,
  verifiers: readonly ProofFileSource[],
  watcher: vscode.FileSystemWatcher,
): vscode.Disposable {
  const refresh = (): void => {
    cancelProofScan(app);
    const scan = new vscode.CancellationTokenSource();
    app.proofScan.value = scan;
    const token = scan.token;
    void refreshProofFiles(app, glob, token).catch((error: unknown) => {
      if (!token.isCancellationRequested)
        log.warn(app, `proof file discovery failed: ${getErrorMessage(error)}`);
    });
  };
  let disposed = false;
  refresh();
  return vscode.Disposable.from(
    guardFolders(() => proofFolders(app), refresh),
    watcher.onDidCreate((uri) => {
      if (matchesAnyVerifier(verifiers, uri.fsPath)) {
        if (!disposed) refresh();
        return;
      }
      void isProofFolder(uri).then((folder) => {
        if (folder && !disposed) refresh();
      });
    }),
    watcher.onDidDelete((uri) => {
      if (matchesAnyVerifier(verifiers, uri.fsPath) || affectsTrackedProofs(app, uri.fsPath)) {
        if (!disposed) refresh();
      }
    }),
    new vscode.Disposable(() => {
      disposed = true;
      cancelProofScan(app);
    }),
  );
}

/** The workspace folders whose proofs are on show: each loaded project's and each proof's. */
function proofFolders(app: App): ReadonlySet<string> {
  const shown = [...app.projectDependencies.peek().keys(), ...app.proofFiles.peek()];
  return new Set(
    shown
      .filter((file) => vscode.workspace.getWorkspaceFolder(vscode.Uri.file(file)) !== undefined)
      .map(directoryOf),
  );
}

/** Whether `uri` is a folder that may hold the user's proofs; one already gone is not. */
async function isProofFolder(uri: vscode.Uri): Promise<boolean> {
  if (EXCLUDED_FOLDER.test(vscode.workspace.asRelativePath(uri, false))) return false;
  try {
    return (await vscode.workspace.fs.stat(uri)).type === vscode.FileType.Directory;
  } catch {
    return false;
  }
}

/** All verification views use the closest containing project. [VERIFY-GENERIC-CODE] */
export function owningProjectOf(file: string, projects: readonly string[]): string | undefined {
  let owner: string | undefined;
  let depth = -1;
  for (const project of projects) {
    if (!isProjectFile(project)) continue;
    const dir = directoryOf(project);
    const length = normalizePath(dir).length;
    if (length > depth && isWithin(file, dir)) {
      owner = project;
      depth = length;
    }
  }
  return owner;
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
  return files.filter((file) => {
    const owner = owningProjectOf(file, projectPaths);
    return owner !== undefined && samePath(owner, projectPath);
  });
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
