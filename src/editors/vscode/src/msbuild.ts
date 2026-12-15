// Asking MSBuild where a project's output actually is.
//
// Implements [DEBUG-FEATURES-LAUNCH-BUILD].
//
// A launch target must never be assembled from a guessed directory layout. The
// hardcoded `bin/Debug/<tfm>/<projectName>.dll` ladder this replaces is wrong
// for a custom `AssemblyName`, a custom `OutputPath`/`ArtifactsPath`, a
// `RuntimeIdentifier`, a non-Debug configuration, and any framework outside its
// fixed list — and it returned a fabricated path as though it had succeeded, so
// the failure surfaced as a raw adapter error instead of a usable message.
//
// `dotnet msbuild -getProperty:A -getProperty:B` emits a JSON document
// (`{"Properties": {...}}`) which is parsed with `JSON.parse`, never scraped.
import { directoryOf, fileNameOf } from './paths';
import { runDotnet } from './dotnet-process';
import { err, ok, type Result } from './result';
import { getErrorMessage, isRecord, splitTrimmed } from './utils';
import type { App } from './app.js';

/** The properties a launch needs from MSBuild. */
export interface ProjectProperties {
  /** Absolute path to the built assembly. Empty for a multi-targeted project. */
  readonly targetPath: string;
  /** The single target framework, or empty when multi-targeted. */
  readonly targetFramework: string;
  /** `;`-separated frameworks when multi-targeted, else empty. */
  readonly targetFrameworks: readonly string[];
  /** `.NETFramework,Version=v4.7`: what a pinned evaluation builds, however it is spelled. */
  readonly targetFrameworkMoniker: string;
  /** `Exe`, `WinExe` or `Library`. */
  readonly outputType: string;
  /**
   * True when the project builds a Microsoft.Testing.Platform test module.
   *
   * This is the property the .NET SDK itself uses to tell the two runners
   * apart, so it is the one SharpLsp asks. `IsTestProject` MUST NOT be used
   * instead: `xunit.v3` leaves it empty. Spec: [TEST-MTP-DETECT].
   */
  readonly isTestingPlatformApplication: boolean;
}

/** MSBuild evaluation is a full project load; a cold one can take a while. */
const EVALUATE_TIMEOUT_MS = 120_000;

const REQUESTED = [
  'TargetPath',
  'TargetFramework',
  'TargetFrameworks',
  'TargetFrameworkMoniker',
  'OutputType',
  'RunCommand',
  'IsTestingPlatformApplication',
] as const;

/** `-getProperty:` arguments for a project, optionally pinned to one TFM. */
function evaluateArgs(projectFile: string, framework?: string, configuration?: string): string[] {
  const args = [
    'msbuild',
    projectFile,
    '-nologo',
    ...(configuration === undefined ? [] : [`-p:Configuration=${configuration}`]),
  ];
  if (framework !== undefined && framework.length > 0) {
    args.push(`-p:TargetFramework=${framework}`);
  }
  for (const property of REQUESTED) args.push(`-getProperty:${property}`);
  return args;
}

/** Every string-valued entry of a bag, ignoring anything else MSBuild emitted. */
function stringEntries(bag: Record<string, unknown>): Map<string, string> {
  const strings = new Map<string, string>();
  for (const [key, value] of Object.entries(bag)) {
    if (typeof value === 'string') strings.set(key, value);
  }
  return strings;
}

/** The `Properties` bag of a `-getProperty` response, or an error. */
function parseProperties(stdout: string): Result<Map<string, string>> {
  const start = stdout.indexOf('{');
  if (start < 0) return err('MSBuild returned no JSON document');
  try {
    const parsed: unknown = JSON.parse(stdout.slice(start));
    if (!isRecord(parsed)) return err('MSBuild JSON was not an object');
    const bag: unknown = parsed.Properties;
    if (!isRecord(bag)) return err('MSBuild JSON had no Properties');
    return ok(stringEntries(bag));
  } catch (error) {
    return err(getErrorMessage(error));
  }
}

/** Split a `;`-separated MSBuild list, dropping empties. */
function splitList(value: string | undefined): string[] {
  return splitTrimmed(value ?? '', ';');
}

/** Evaluate `projectFile`, optionally pinned to a single target framework. */
export async function evaluateProject(
  app: App,
  projectFile: string,
  framework?: string,
  configuration?: string,
): Promise<Result<ProjectProperties>> {
  const run = await runDotnet(
    app,
    evaluateArgs(projectFile, framework, configuration),
    directoryOf(projectFile),
    EVALUATE_TIMEOUT_MS,
  );
  if (run.failed) {
    const reason = run.errorMessage ?? '';
    return err(reason.length > 0 ? reason : run.stderr);
  }
  const bag = parseProperties(run.stdout);
  if (!bag.ok) return bag;
  return ok({
    targetPath: bag.value.get('TargetPath') ?? '',
    targetFramework: bag.value.get('TargetFramework') ?? '',
    targetFrameworks: splitList(bag.value.get('TargetFrameworks')),
    targetFrameworkMoniker: bag.value.get('TargetFrameworkMoniker') ?? '',
    outputType: bag.value.get('OutputType') ?? '',
    isTestingPlatformApplication:
      (bag.value.get('IsTestingPlatformApplication') ?? '').trim().toLowerCase() === 'true',
  });
}

/**
 * `TargetPath` for a project, re-querying per framework when multi-targeted.
 *
 * A bare `-getProperty:TargetPath` on a multi-targeted project returns an EMPTY
 * string and exit code 0 — the outer build has no single target. The framework
 * whose output already exists is preferred so a user who built one TFM debugs
 * that one; otherwise the first declared framework wins.
 */
export async function resolveTargetPath(
  app: App,
  projectFile: string,
  exists: (candidate: string) => boolean,
): Promise<Result<ProjectProperties>> {
  const evaluated = await evaluateProject(app, projectFile);
  if (!evaluated.ok) return evaluated;
  if (evaluated.value.targetPath.length > 0) return evaluated;

  const frameworks = evaluated.value.targetFrameworks;
  if (frameworks.length === 0) {
    return err(`MSBuild reported no TargetPath for ${fileNameOf(projectFile)}`);
  }
  return await pickFramework(app, projectFile, frameworks, exists);
}

/** First multi-target framework whose output exists, else the first declared. */
async function pickFramework(
  app: App,
  projectFile: string,
  frameworks: readonly string[],
  exists: (candidate: string) => boolean,
): Promise<Result<ProjectProperties>> {
  let firstDeclared: ProjectProperties | undefined;
  for (const framework of frameworks) {
    const pinned = await evaluateProject(app, projectFile, framework);
    if (!pinned.ok) continue;
    firstDeclared ??= pinned.value;
    if (exists(pinned.value.targetPath)) return ok(pinned.value);
  }
  if (firstDeclared !== undefined) return ok(firstDeclared);
  return err(`no target framework of ${fileNameOf(projectFile)} could be evaluated`);
}

/** True when MSBuild says the project produces a runnable assembly. */
export function isRunnableOutputType(outputType: string): boolean {
  const normalized = outputType.trim().toLowerCase();
  return normalized === 'exe' || normalized === 'winexe';
}
