/**
 * Finding the Microsoft.Testing.Platform test modules of a target.
 *
 * MTP prints no `Test run for <assembly>` banner, so the assemblies cannot be
 * scraped out of a listing the way the VSTest path scrapes them. They come from
 * MSBuild instead, which is the only source that survives a custom
 * `AssemblyName`, a custom `OutputPath`, an `ArtifactsPath` or a
 * `RuntimeIdentifier`.
 *
 * Nothing here throws: a project that cannot be evaluated adds a warning and
 * leaves the other projects alone.
 *
 * Implements [TEST-MTP-MODULES].
 */

import * as fs from 'node:fs';
import { testConfiguration, testConfigurationArgs } from './test-configuration';
import { directoryOf, hasExtension, isProjectFile, joinPath, resolvePath } from './paths';
import { DOTNET_TIMEOUT_MS, runDotnet } from './dotnet-process.js';
import { evaluateProject, type ProjectProperties } from './msbuild.js';
import type { App } from './app.js';

/** Solution file extensions `dotnet sln list` accepts. */
const SOLUTION_EXTENSIONS = ['.sln', '.slnx', '.slnf'] as const;

/** NuGet package ids whose presence makes a project a possible MTP module. */
const MTP_PACKAGE_IDS = [
  'Microsoft.Testing.Platform',
  'Microsoft.Testing.Platform.MSBuild',
] as const;

/** The test host package every VSTest test project restores. */
const VSTEST_SDK_ID = 'Microsoft.NET.Test.Sdk';

/**
 * True when `target`'s RESTORED package graph holds a Microsoft.Testing.Platform
 * package, `false` when it holds none, `undefined` when nothing is restored to
 * read. Parsed, never searched: the assets file is JSON.
 *
 * This is the cheap half of [TEST-MTP-DETECT]: it decides whether a project is
 * worth an MSBuild evaluation BEFORE the doomed VSTest passes run, using the
 * package graph restore wrote — the same graph that makes
 * `IsTestingPlatformApplication` true transitively (xunit.v3, TUnit, MSTest 4).
 * It never overrides the property: only MSBuild's own evaluation decides that a
 * project IS an MTP application, so a library that merely references the
 * package stays a library.
 */
export function referencesMtpPackage(projectFile: string): boolean | undefined {
  return referencesPackage(projectFile, MTP_PACKAGE_IDS);
}

/**
 * True when `projectFile`'s restored package graph holds `Microsoft.NET.Test.Sdk`,
 * the package every VSTest test project carries. A project MSBuild did NOT name
 * an MTP module that carries it is a VSTest test project beside the MTP ones.
 */
export function referencesVsTestSdk(projectFile: string): boolean {
  return referencesPackage(projectFile, [VSTEST_SDK_ID]) === true;
}

/** True when the restored graph holds any of `ids`; `undefined` when unreadable. */
function referencesPackage(projectFile: string, ids: readonly string[]): boolean | undefined {
  const assets = joinPath(directoryOf(projectFile), 'obj', 'project.assets.json');
  let parsed: unknown;
  try {
    parsed = JSON.parse(fs.readFileSync(assets, 'utf8'));
  } catch {
    return undefined;
  }
  if (!isRecord(parsed)) return undefined;
  const libraries = parsed.libraries;
  if (!isRecord(libraries)) return undefined;
  return Object.keys(libraries).some((id) => ids.includes(id.split('/')[0] ?? ''));
}

/** True for a plain object, so a JSON shape is narrowed before it is read. */
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** Everything `dotnet build <folder>` picks up from a folder's top level. */
const BUILDABLE_EXTENSIONS = ['.csproj', '.fsproj', '.vbproj', ...SOLUTION_EXTENSIONS] as const;

/** Glob for every buildable file; VS Code matches it against the absolute path. */
export const BUILDABLE_FILE_GLOB = `**/*.{${BUILDABLE_EXTENSIONS.map((extension) => extension.slice(1)).join(',')}}`;

/** One MTP test project and the modules its target frameworks produced. */
export interface MtpProject {
  /** Absolute path of the project file. */
  readonly projectFile: string;
  /** Absolute paths of the built test modules, one per target framework. */
  readonly modules: readonly string[];
}

/** What a module sweep found. Never an exception. */
export interface MtpProjectScan {
  readonly projects: readonly MtpProject[];
  readonly warnings: readonly string[];
}

/** True when `target` is a solution file `dotnet sln list` understands. */
export function isSolutionFile(target: string): boolean {
  return hasExtension(target, ...SOLUTION_EXTENSIONS);
}

/**
 * The project paths in `dotnet sln <solution> list` output.
 *
 * The command prints a two-line header (`Project(s)` and a rule) before the
 * paths, and the paths are RELATIVE to the solution. Lines are classified one
 * by one rather than sliced past a fixed header: a localized or a future header
 * would otherwise turn into a project path that does not exist.
 */
export function parseSolutionProjects(output: string, solutionDir: string): string[] {
  const projects: string[] = [];
  for (const raw of output.split('\n')) {
    const line = raw.trim();
    if (!isProjectFile(line)) continue;
    projects.push(resolvePath(solutionDir, line));
  }
  return projects;
}

/** True when `name` is a file `dotnet build <folder>` would pick up. */
function isBuildable(name: string): boolean {
  return hasExtension(name, ...BUILDABLE_EXTENSIONS);
}

/** The buildable files DIRECTLY inside `dir`; undefined when it cannot be read. */
function readBuildableFiles(dir: string): string[] | undefined {
  try {
    return fs
      .readdirSync(dir, { withFileTypes: true })
      .filter((entry) => entry.isFile() && isBuildable(entry.name))
      .map((entry) => joinPath(dir, entry.name));
  } catch {
    return undefined;
  }
}

/** The project and solution files DIRECTLY inside `dir`, never below it. */
function buildableFilesIn(dir: string): string[] {
  return readBuildableFiles(dir) ?? [];
}

/**
 * True when `dotnet test <dir>` has something to resolve. An unreadable folder
 * counts: `dotnet` then refuses it, and that reaches the user as an error row,
 * where calling it empty would erase its tree. [TEST-DISCOVERY-TARGETS]
 */
export function holdsBuildableFile(dir: string): boolean {
  return readBuildableFiles(dir)?.length !== 0;
}

/** True when `target` is a directory on disk. */
function isDirectory(target: string): boolean {
  try {
    return fs.statSync(target).isDirectory();
  } catch {
    return false;
  }
}

/** Directory containing a target path (the path itself when it is a directory). */
export function dirOf(target: string): string {
  return isDirectory(target) ? target : directoryOf(target);
}

/**
 * The project files of `target`, resolved the way `dotnet` itself resolves it.
 *
 * A solution lists its projects, and a project file is that ONE project, never
 * its neighbours. A folder is the single project or solution file directly in
 * it: `dotnet` refuses a folder holding several (MSB1011) or none (MSB1003),
 * and so does this. Walking the folder instead listed modules an EARLIER build
 * had left on disk, as if they were live, while every run's build failed.
 */
export async function projectsOf(app: App, target: string, timeoutMs: number): Promise<string[]> {
  if (isSolutionFile(target)) {
    const dir = directoryOf(target);
    const run = await runDotnet(app, ['sln', target, 'list'], dir, timeoutMs);
    return parseSolutionProjects(run.stdout, dir);
  }
  if (!isDirectory(target)) return [target];
  const [only, ...others] = buildableFilesIn(target);
  return only === undefined || others.length > 0 ? [] : await projectsOf(app, only, timeoutMs);
}

/**
 * Every module of one MTP project, from the evaluation already in hand.
 *
 * A multi-targeted project reports an EMPTY `TargetPath` from the outer build —
 * it has no single target — and one module per declared framework instead. Both
 * shapes are handled here so the caller sees a plain list of modules.
 */
async function modulesOf(
  app: App,
  projectFile: string,
  evaluated: ProjectProperties,
): Promise<string[]> {
  if (evaluated.targetPath.length > 0) return [evaluated.targetPath];
  const modules: string[] = [];
  for (const framework of evaluated.targetFrameworks) {
    const pinned = await evaluateProject(
      app,
      projectFile,
      framework,
      await testConfiguration(app, projectFile),
    );
    if (pinned.ok && pinned.value.targetPath.length > 0) modules.push(pinned.value.targetPath);
  }
  return modules;
}

/**
 * One project's MTP verdict from ONE evaluation, plus any diagnostic. The
 * modules are the ones MSBuild NAMES; whether they exist is the build's say.
 */
async function evaluateCandidate(
  app: App,
  projectFile: string,
): Promise<{ candidate: MtpProject | undefined; warnings: string[] }> {
  const evaluated = await evaluateProject(
    app,
    projectFile,
    undefined,
    await testConfiguration(app, projectFile),
  );
  if (!evaluated.ok) {
    return {
      candidate: undefined,
      warnings: [`Could not evaluate ${projectFile}: ${evaluated.error}`],
    };
  }
  if (!evaluated.value.isTestingPlatformApplication) return { candidate: undefined, warnings: [] };
  return {
    candidate: { projectFile, modules: await modulesOf(app, projectFile, evaluated.value) },
    warnings: [],
  };
}

/** Every MTP project of `target` as MSBuild evaluates it. Nothing is built. */
async function findMtpProjects(
  app: App,
  target: string,
  timeoutMs: number,
  worthEvaluating: (projectFile: string) => boolean = () => true,
): Promise<MtpProjectScan> {
  const candidates: MtpProject[] = [];
  const warnings: string[] = [];
  for (const projectFile of await projectsOf(app, target, timeoutMs)) {
    if (!worthEvaluating(projectFile)) continue;
    const found = await evaluateCandidate(app, projectFile);
    warnings.push(...found.warnings);
    if (found.candidate !== undefined) candidates.push(found.candidate);
  }
  return { projects: candidates, warnings };
}

/**
 * The MTP projects MSBuild evaluates in `target`, WITHOUT building, reading only
 * projects whose restored package graph holds an MTP package.
 *
 * This is the BEFORE-VSTest half of [TEST-MTP-DETECT] (#581): a project that
 * references Microsoft.Testing.Platform — through `xunit.v3` or TUnit, or by
 * itself — must never reach the VSTest target, which the .NET 10 SDK refuses
 * outright for it. Reading the assets file first keeps the check off the hot
 * path of every sweep: a solution whose projects hold no MTP package pays one
 * JSON read per project, and a project nothing has restored yet is left to the
 * VSTest passes, which restore it — the probe that runs after them
 * ({@link probeMtpProjects}) evaluates exhaustively and also catches a project
 * that sets `IsTestingPlatformApplication` itself with no MTP package at all.
 */
export async function evaluatedMtpProjects(
  app: App,
  target: string,
  timeoutMs: number = DOTNET_TIMEOUT_MS,
): Promise<MtpProjectScan> {
  return await findMtpProjects(
    app,
    target,
    timeoutMs,
    (projectFile) => referencesMtpPackage(projectFile) === true,
  );
}

/** The candidates whose modules the build really produced. */
function onDisk(candidates: readonly MtpProject[], warnings: readonly string[]): MtpProjectScan {
  const projects: MtpProject[] = [];
  const all = [...warnings];
  for (const candidate of candidates) {
    const modules = candidate.modules.filter((module) => fs.existsSync(module));
    if (modules.length > 0) projects.push({ projectFile: candidate.projectFile, modules });
    else all.push(`MTP test project built no module that exists on disk: ${candidate.projectFile}`);
  }
  return { projects, warnings: all };
}

/** Resolve current MSBuild outputs after a build, without building again. */
export async function builtMtpProjects(
  app: App,
  target: string,
  timeoutMs: number,
): Promise<MtpProjectScan> {
  const found = await findMtpProjects(app, target, timeoutMs);
  return onDisk(found.projects, found.warnings);
}

/** Build `target` so every test module exists before anything is asked of it. */
export async function buildTarget(
  app: App,
  target: string,
  cwd: string,
  timeoutMs: number,
  signal?: AbortSignal,
): Promise<string[]> {
  const positional = cwd === target ? [] : [target];
  const run = await runDotnet(
    app,
    ['build', ...positional, '--nologo', ...(await testConfigurationArgs(app, target))],
    cwd,
    timeoutMs,
    signal,
  );
  if (!run.failed) return [];
  const detail = `${run.stdout}\n${run.stderr}`.trim().slice(-2_000);
  return [`dotnet build reported a failure: ${run.errorMessage ?? 'unknown'}; output: ${detail}`];
}

/**
 * Build `target`, then report its MTP test projects and their modules.
 *
 * The build comes FIRST because nothing may have restored the target yet, and
 * `IsTestingPlatformApplication` comes from the test framework's package: an
 * unrestored MTP project evaluates as an ordinary one.
 *
 * A build FAILURE is a warning, not a stop: a solution whose sibling project
 * does not compile still has modules from the projects that did, and dropping
 * them would blank the Testing view over an unrelated error.
 */
export async function scanMtpProjects(
  app: App,
  target: string,
  cwd: string,
  timeoutMs: number = DOTNET_TIMEOUT_MS,
): Promise<MtpProjectScan> {
  const built = await buildTarget(app, target, cwd, timeoutMs);
  const found = await builtMtpProjects(app, target, timeoutMs);
  return { projects: found.projects, warnings: [...built, ...found.warnings] };
}

/**
 * Build and report `found`'s candidates — the tail a probe runs once MSBuild has
 * named an MTP project. Nothing is built when it named none.
 */
export async function probeScan(
  app: App,
  found: MtpProjectScan,
  target: string,
  cwd: string,
  timeoutMs: number,
): Promise<MtpProjectScan> {
  if (found.projects.length === 0) return { projects: [], warnings: found.warnings };
  const built = await buildTarget(app, target, cwd, timeoutMs);
  return onDisk(found.projects, [...found.warnings, ...built]);
}

/**
 * Report the MTP test projects of a target the VSTest passes have just
 * restored, building it only when there turns out to be one.
 *
 * This runs after EVERY VSTest sweep that attributed no assembly — a library
 * solution with the Testing view open, a VSTest solution that failed to build.
 * Evaluating first is what keeps such a sweep at the one build VSTest already
 * paid for. Spec: [TEST-MTP-DETECT].
 */
export async function probeMtpProjects(
  app: App,
  target: string,
  cwd: string,
  timeoutMs: number = DOTNET_TIMEOUT_MS,
): Promise<MtpProjectScan> {
  return await probeScan(
    app,
    await findMtpProjects(app, target, timeoutMs),
    target,
    cwd,
    timeoutMs,
  );
}
