/**
 * Starter proof scaffolding, F#-first project ordering and tool probing for the Add
 * Formal Verification wizard. `sharplsp.toml` is edited by the host as a TOML
 * document (`sharplsp/verify/addVerifiers`), never as text here.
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

/** Create starter proof files atomically, never overwriting existing ones. */
export function scaffoldVerification(
  target: WizardTarget,
  selected: readonly VerifyProviderId[],
): ScaffoldResult {
  const createdFiles: string[] = [];
  const proofsDir = joinPath(target.directory, 'proofs');
  const stem = sanitizeProofStem(
    target.projectPath !== undefined ? fileStemOf(target.projectPath) : target.label,
  );
  try {
    const primary = writeStarterProofs(target, proofsDir, stem, selected, createdFiles);
    return { createdFiles, ...(primary !== undefined ? { primaryProofFile: primary } : {}) };
  } catch (error) {
    removeCreatedFiles(createdFiles);
    throw error;
  }
}

/** Remove starter files created during a failed scaffold or config update. */
export function removeCreatedFiles(files: readonly string[]): void {
  for (const filePath of files) {
    fs.rmSync(filePath, { force: true });
  }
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
    const sizzleCs = joinPath(target.directory, `${stem}Contracts.cs`);
    writeIfAbsent(sizzleCs, starterSizzleCSharpFile(stem), createdFiles);
    primary ??= sizzleCs;
  }
  return primary;
}

function writeIfAbsent(filePath: string, content: string, createdFiles: string[]): void {
  fs.mkdirSync(directoryOf(filePath), { recursive: true });
  try {
    fs.writeFileSync(filePath, content, { encoding: 'utf8', flag: 'wx' });
    createdFiles.push(filePath);
  } catch (error) {
    if (isErrnoCode(error, 'EEXIST')) return;
    throw error;
  }
}

function isErrnoCode(error: unknown, code: string): boolean {
  return typeof error === 'object' && error !== null && 'code' in error && error.code === code;
}

/** A file stem that is also a valid Muro and Lean name: never empty, never a leading digit. */
function sanitizeProofStem(raw: string): string {
  const cleaned = raw.replace(/[^A-Za-z0-9_]/g, '');
  return cleaned === '' || /^\d/.test(cleaned) ? `Proofs${cleaned}` : cleaned;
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

function starterSizzleCSharpFile(stem: string): string {
  return [
    `// Starter Sizzle C# contracts for ${stem} ([VERIFY-ADAPTERS-SIZZLE]).`,
    '// Add the Sizzle.Sdk package to prove [Rule]/[Requires]/[Ensures] contracts via LeanCIL.',
    `namespace ${stem};`,
    '',
    `public static class ${stem}Contracts`,
    '{',
    '    // [Rule] / [Requires(x >= 0)] / [Ensures(Result >= 0)]',
    '    public static int Identity(int x) => x;',
    '}',
    '',
  ].join('\n');
}

function starterLeanTestingJson(target: WizardTarget): string {
  const include =
    target.kind === 'fsharp'
      ? ['**/*.fs']
      : target.kind === 'csharp'
        ? ['**/*.cs']
        : ['**/*.fs', '**/*.cs'];
  const manifest = {
    leanDirectory: 'proofs',
    leanSources: ['proofs'],
    sources: {
      roots: ['.'],
      include,
      exclude: ['**/obj/**', '**/bin/**'],
    },
    inventory: 'proofs/method_inventory.json',
    lawsManifest: 'proofs/laws-manifest.json',
    coverageBaseline: 'proofs/method_coverage_baseline.json',
    conformanceVectors: 'proofs/conformance_vectors.json',
  };
  return `${JSON.stringify(manifest, null, 2)}\n`;
}
