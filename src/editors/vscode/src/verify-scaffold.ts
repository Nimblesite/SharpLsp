/**
 * Pure scaffolding, F#-first project ordering, tool probing, and `sharplsp.toml`
 * `[verify]` updates for the Add Formal Verification wizard.
 * Implements [VERIFY-UI-WIZARD], [VERIFY-CONFIG], [VERIFY-INVARIANTS-SAFETY],
 * and [VERIFY-ADAPTERS-SIZZLE].
 */
import * as fs from 'node:fs';
import * as os from 'node:os';
import {
  directoryOf,
  executableName,
  fileNameOf,
  fileStemOf,
  hasExtension,
  joinPath,
  resolvePath,
  searchPathDelimiter,
} from './paths.js';

export type VerifyProviderId = 'muro' | 'lean' | 'leantesting' | 'leancil' | 'sizzle';
export type TargetKind = 'fsharp' | 'csharp' | 'workspace';

export interface WizardTarget {
  readonly label: string;
  readonly description: string;
  readonly directory: string;
  readonly projectPath?: string;
  readonly kind: TargetKind;
}

export interface ProviderDescriptor {
  readonly id: VerifyProviderId;
  readonly displayName: string;
  readonly binary: string;
  readonly summary: string;
  readonly installHint: string;
  readonly csharpOnly: boolean;
}

export interface ToolProbeResult {
  readonly descriptor: ProviderDescriptor;
  readonly available: boolean;
  readonly resolvedPath?: string;
}

export interface ScaffoldResult {
  readonly createdFiles: readonly string[];
  readonly tomlPath: string;
  readonly primaryProofFile?: string;
}

const PROVIDERS: readonly ProviderDescriptor[] = [
  {
    id: 'muro',
    displayName: 'Muro (v0.28.23)',
    binary: 'muro',
    summary: 'Spec, executable run, explicit evidence proofs & F#/C# xUnit test emission',
    installHint: 'mix escript.install hex muro 0.28.23',
    csharpOnly: false,
  },
  {
    id: 'lean',
    displayName: 'Lean 4',
    binary: 'lean',
    summary: 'Batch theorem checking with sorry/admit and custom-axiom soundness audit',
    installHint: 'https://lean-lang.org/install/',
    csharpOnly: false,
  },
  {
    id: 'leantesting',
    displayName: 'LeanTesting',
    binary: 'leantesting',
    summary: 'F# and C# code-to-proof manifests, LT0002 drift checks & xUnit vectors',
    installHint: 'dotnet tool install -g Soltes.LeanTesting.Tool',
    csharpOnly: false,
  },
  {
    id: 'leancil',
    displayName: 'LeanCIL',
    binary: 'leancil',
    summary: 'Lean 4 proofs directly over compiled F# and C# Release .dll CIL bytecode',
    installHint: 'https://github.com/NethermindEth/LeanCIL',
    csharpOnly: false,
  },
  {
    id: 'sizzle',
    displayName: 'Sizzle (C# only)',
    binary: 'sizzle',
    summary: 'Inline C# [Rule]/[Requires]/[Ensures] contracts proved via LeanCIL (net11.0)',
    installHint: 'https://github.com/simon-ai-labs/sizzle',
    csharpOnly: true,
  },
];

/** Order wizard targets F# first (`.fsproj`), then C# (`.csproj`), then workspace roots. */
export function discoverWizardTargets(
  projectPaths: readonly string[],
  workspaceRoots: readonly string[],
): readonly WizardTarget[] {
  const fsharp = projectPaths
    .filter((file) => hasExtension(file, '.fsproj'))
    .sort((a, b) => fileStemOf(a).localeCompare(fileStemOf(b)))
    .map((file) => projectTarget(file, 'fsharp'));
  const csharp = projectPaths
    .filter((file) => hasExtension(file, '.csproj'))
    .sort((a, b) => fileStemOf(a).localeCompare(fileStemOf(b)))
    .map((file) => projectTarget(file, 'csharp'));
  const roots = workspaceRoots.map((dir): WizardTarget => ({
    label: fileNameOf(dir),
    description: 'Workspace root',
    directory: resolvePath(dir),
    kind: 'workspace',
  }));
  return [...fsharp, ...csharp, ...roots];
}

/** Providers eligible for `kind`: Sizzle is strictly C#-only ([VERIFY-ADAPTERS-SIZZLE]). */
export function providersForTarget(kind: TargetKind): readonly ProviderDescriptor[] {
  return PROVIDERS.filter((provider) => !provider.csharpOnly || kind === 'csharp');
}

/** Probe each eligible verifier binary on configured path (if trusted) or PATH/tool dirs. */
export function probeProviders(
  kind: TargetKind,
  configuredPaths: Readonly<Record<string, string>>,
  trustedWorkspace: boolean,
  envPath: string = process.env.PATH ?? '',
): readonly ToolProbeResult[] {
  const dirs = toolSearchDirectories(envPath);
  return providersForTarget(kind).map((descriptor) => {
    const configured = configuredPaths[descriptor.id]?.trim() ?? '';
    const resolvedPath = findToolBinary(descriptor.binary, configured, trustedWorkspace, dirs);
    return {
      descriptor,
      available: resolvedPath !== undefined,
      ...(resolvedPath !== undefined ? { resolvedPath } : {}),
    };
  });
}

/** Create starter proof files (never overwriting existing ones) and update `sharplsp.toml`. */
export function scaffoldVerification(
  target: WizardTarget,
  selected: readonly VerifyProviderId[],
  workspaceRoot: string,
): ScaffoldResult {
  const createdFiles: string[] = [];
  const proofsDir = joinPath(target.directory, 'proofs');
  const stem = sanitizeProofStem(
    target.projectPath !== undefined ? fileStemOf(target.projectPath) : target.label,
  );
  const primary = writeStarterProofs(target, proofsDir, stem, selected, createdFiles);
  const tomlPath = joinPath(resolvePath(workspaceRoot), 'sharplsp.toml');
  const existingToml = fs.existsSync(tomlPath) ? fs.readFileSync(tomlPath, 'utf8') : undefined;
  const updatedToml = upsertVerifyToml(existingToml, selected);
  fs.mkdirSync(directoryOf(tomlPath), { recursive: true });
  fs.writeFileSync(tomlPath, updatedToml, 'utf8');
  return {
    createdFiles,
    tomlPath,
    ...(primary !== undefined ? { primaryProofFile: primary } : {}),
  };
}

/** Merge `verifiers` into `[verify]` of `sharplsp.toml`, preserving all other sections. */
export function upsertVerifyToml(
  existing: string | undefined,
  verifiers: readonly VerifyProviderId[],
): string {
  const source = existing ?? '';
  const lines = source === '' ? [] : source.split(/\r?\n/);
  const sectionStart = lines.findIndex((line) => /^\s*\[verify\]\s*(#.*)?$/.test(line));
  if (sectionStart === -1) {
    return appendVerifySection(source, verifiers);
  }
  const sectionEnd = findSectionEnd(lines, sectionStart + 1);
  return replaceVerifiersLine(lines, sectionStart, sectionEnd, verifiers);
}

// ── Internal helpers ─────────────────────────────────────────────

function projectTarget(projectPath: string, kind: 'fsharp' | 'csharp'): WizardTarget {
  const absolute = resolvePath(projectPath);
  return {
    label: fileStemOf(absolute),
    description: `${kind === 'fsharp' ? 'F#' : 'C#'} (${fileNameOf(absolute)})`,
    directory: directoryOf(absolute),
    projectPath: absolute,
    kind,
  };
}

function toolSearchDirectories(envPath: string): readonly string[] {
  const fromPath = envPath.split(searchPathDelimiter).filter((entry) => entry.trim() !== '');
  const home = os.homedir();
  return [...fromPath, joinPath(home, '.elan', 'bin'), joinPath(home, '.dotnet', 'tools')];
}

function findToolBinary(
  binary: string,
  configured: string,
  trustedWorkspace: boolean,
  searchDirs: readonly string[],
): string | undefined {
  if (configured !== '' && trustedWorkspace && isExistingFile(configured)) {
    return resolvePath(configured);
  }
  const fileName = executableName(binary);
  for (const dir of searchDirs) {
    const candidate = joinPath(dir, fileName);
    if (isExistingFile(candidate)) return candidate;
  }
  return undefined;
}

function isExistingFile(filePath: string): boolean {
  try {
    return fs.statSync(filePath).isFile();
  } catch {
    return false;
  }
}

function writeStarterProofs(
  target: WizardTarget,
  proofsDir: string,
  stem: string,
  selected: readonly VerifyProviderId[],
  createdFiles: string[],
): string | undefined {
  let primary: string | undefined;
  if (selected.includes('muro')) {
    const muroPath = joinPath(proofsDir, `${stem}.muro`);
    writeIfAbsent(muroPath, starterMuroBook(stem), createdFiles);
    primary ??= muroPath;
  }
  if (
    selected.includes('lean') ||
    selected.includes('leantesting') ||
    selected.includes('leancil')
  ) {
    const leanPath = joinPath(proofsDir, `${stem}.lean`);
    writeIfAbsent(leanPath, starterLeanFile(stem), createdFiles);
    primary ??= leanPath;
  }
  if (selected.includes('leantesting')) {
    const ltPath = joinPath(target.directory, 'leantesting.json');
    writeIfAbsent(ltPath, starterLeanTestingJson(target), createdFiles);
  }
  if (selected.includes('sizzle') && target.kind === 'csharp') {
    const sizzleLean = joinPath(proofsDir, `${stem}Contracts.lean`);
    writeIfAbsent(sizzleLean, starterLeanFile(`${stem}Contracts`), createdFiles);
    primary ??= sizzleLean;
  }
  return primary;
}

function writeIfAbsent(filePath: string, content: string, createdFiles: string[]): void {
  if (fs.existsSync(filePath)) return;
  fs.mkdirSync(directoryOf(filePath), { recursive: true });
  fs.writeFileSync(filePath, content, 'utf8');
  createdFiles.push(filePath);
}

function sanitizeProofStem(raw: string): string {
  const cleaned = raw.replace(/[^A-Za-z0-9_]/g, '');
  return cleaned === '' ? 'Proofs' : cleaned;
}

function starterMuroBook(stem: string): string {
  return [
    `-- ${stem}.muro: starter Muro v0.28.23 proof book (model only until bridged).`,
    `def ${stem.toLowerCase()}-id : run Π (%1 x : Nat) → Nat :=`,
    `  λ (%1 x : Nat) → x`,
    '',
    `def ${stem.toLowerCase()}-id-ok : evidence {${stem.toLowerCase()}-id 1 ≡ 1 : Nat} := refl`,
    '',
  ].join('\n');
}

function starterLeanFile(stem: string): string {
  return [
    `/-! Starter Lean 4 proof module for ${stem} (zero sorry, zero custom axioms). -/`,
    `namespace ${stem}`,
    '',
    'def identity (x : Nat) : Nat := x',
    '',
    'theorem identity_eq (x : Nat) : identity x = x := rfl',
    '',
    `end ${stem}`,
    '',
  ].join('\n');
}

function starterLeanTestingJson(target: WizardTarget): string {
  const include = target.kind === 'fsharp' ? '**/*.fs' : '**/*.cs';
  const manifest = {
    leanDirectory: 'proofs',
    leanSources: ['proofs'],
    sources: {
      roots: ['.'],
      include: [include],
      exclude: ['**/obj/**', '**/bin/**'],
    },
    inventory: 'proofs/method_inventory.json',
    lawsManifest: 'proofs/laws-manifest.json',
    coverageBaseline: 'proofs/method_coverage_baseline.json',
    conformanceVectors: 'proofs/conformance_vectors.json',
  };
  return `${JSON.stringify(manifest, null, 2)}\n`;
}

function appendVerifySection(source: string, verifiers: readonly VerifyProviderId[]): string {
  const prefix = source.trimEnd();
  const rendered = formatVerifiersArray(dedupeVerifiers([], verifiers));
  const block = `[verify]\nverifiers = ${rendered}\nverify_on_save = true\n`;
  return prefix === '' ? block : `${prefix}\n\n${block}`;
}

function findSectionEnd(lines: readonly string[], startIdx: number): number {
  for (let i = startIdx; i < lines.length; i += 1) {
    const line = lines[i];
    if (line !== undefined && /^\s*\[/.test(line)) return i;
  }
  return lines.length;
}

function replaceVerifiersLine(
  lines: string[],
  sectionStart: number,
  sectionEnd: number,
  verifiers: readonly VerifyProviderId[],
): string {
  for (let i = sectionStart + 1; i < sectionEnd; i += 1) {
    const line = lines[i];
    if (line === undefined || !/^\s*verifiers\s*=/.test(line)) continue;
    const existingIds = parseInlineStringArray(line);
    const merged = dedupeVerifiers(existingIds, verifiers);
    lines[i] = `verifiers = ${formatVerifiersArray(merged)}`;
    return `${lines.join('\n').trimEnd()}\n`;
  }
  const merged = dedupeVerifiers([], verifiers);
  lines.splice(sectionStart + 1, 0, `verifiers = ${formatVerifiersArray(merged)}`);
  return `${lines.join('\n').trimEnd()}\n`;
}

function parseInlineStringArray(line: string): readonly string[] {
  const open = line.indexOf('[');
  const close = line.lastIndexOf(']');
  if (open === -1 || close <= open) return [];
  const inner = line.slice(open + 1, close);
  const out: string[] = [];
  for (const match of inner.matchAll(/"([^"]+)"/g)) {
    const value = match[1];
    if (value !== undefined) out.push(value);
  }
  return out;
}

function dedupeVerifiers(
  existing: readonly string[],
  added: readonly VerifyProviderId[],
): readonly string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const id of [...existing, ...added]) {
    if (seen.has(id)) continue;
    seen.add(id);
    out.push(id);
  }
  return out;
}

function formatVerifiersArray(ids: readonly string[]): string {
  return `[${ids.map((id) => `"${id}"`).join(', ')}]`;
}
