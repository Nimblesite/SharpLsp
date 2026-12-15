// Harness and assertions for the F5 / no-launch.json suite.
//
// Spec: [DEBUG-FEATURES-LAUNCH-NOCONFIG], [DEBUG-FEATURES-LAUNCH-BUILD],
// [DEBUG-FEATURES-LAUNCH-DYNAMIC].
//
// Split out of debug-e2e.test.ts so it clears the 500-line ceiling. Each
// `assert*` bundles the checks that belong to one step of a gesture, so the
// suite reads as a sequence of interactions without thinning the assertions.
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { createRequire } from 'node:module';
import * as vscode from 'vscode';
import type { App } from '../../app.js';
import { SharpLspLaunchProvider } from '../../debug.js';
import {
  DEBUG_TYPE_ID,
  DebugSessionRecorder,
  contributes,
  fakeFolder,
  stopAnyDebugSession,
} from './run-debug-kit';
import { TFM, buildProject, writeCSharpConsole, type ConsoleProject } from './run-debug-fixtures';
import { closeAllEditors, comparablePath, removeDirRecursive } from './test-helpers';
import { installUiStubs, type UiStubs } from './ui-stubs';
import { DEBUG_SESSION_MS } from './test-timeouts';

// Spec: [DEBUG-FEATURES-LAUNCH-NOCONFIG], [DEBUG-FEATURES-LAUNCH-BUILD],
// [DEBUG-FEATURES-LAUNCH-NODEBUG], [DEBUG-FEATURES-LAUNCH-DYNAMIC]. The F5
// contract: what the provider must make of the object VS Code hands it on F5
// with no launch.json, and whether the manifest teaches the defaults the live
// provider produces. Only `SharpLspLaunchProvider` is imported: the internal
// resolvers implement the hardcoded `bin/Debug/<tfm>/` ladder that
// [DEBUG-FEATURES-LAUNCH-BUILD] calls non-conforming, so pinning their return
// values would pin the defect. Neighbouring ground: target resolution in
// run-debug-target, profile parsing in run-debug-profiles, manifest shape in
// run-debug-contributions, commands in run-debug-commands, netcoredbg in
// debug-adapter-e2e. registerDebugAdapter() is never called — the extension
// registered provider, factory and command at activation.

/** The real `node:fs` module object, not the getter-backed namespace copy. */
const realFs = createRequire(__filename)('node:fs') as typeof fs;

/** Frameworks no surface may still name once the resolver settled on `TFM`. */
const STALE_FRAMEWORKS: readonly string[] = ['net6.0', 'net7.0', 'net8.0', 'net9.0'];

export function provider(app: App): SharpLspLaunchProvider {
  return new SharpLspLaunchProvider(app);
}

/** Per-test fixtures shared by both suites in this file. */
export interface Harness {
  readonly tmpDir: string;
  readonly stubs: UiStubs;
  readonly recorder: DebugSessionRecorder;
}

/** Register mocha setup/teardown for a suite and hand back an accessor. */
export function useHarness(prefix: string): () => Harness {
  let current: Harness | undefined;
  setup(() => {
    current = {
      tmpDir: fs.mkdtempSync(path.join(os.tmpdir(), prefix)),
      stubs: installUiStubs(),
      recorder: new DebugSessionRecorder(),
    };
  });
  teardown(async function () {
    // Awaits stopAnyDebugSession's DEBUG_SESSION_MS poll; the ceiling must sit
    // above it so the poll's own message wins ([DIST-CI-VSIX-SHARDS-TIMEOUTS]).
    this.timeout(DEBUG_SESSION_MS + 5_000);
    const active = current;
    current = undefined;
    if (active === undefined) return;
    active.recorder.dispose();
    active.stubs.restore();
    await stopAnyDebugSession();
    await closeAllEditors();
    removeDirRecursive(active.tmpDir);
  });
  return () => {
    if (current === undefined) assert.fail('the harness must be created in setup');
    return current;
  };
}

/** Resolve through the provider, failing loudly when it prevents the session. */
export async function resolveConfig(
  app: App,
  folder: vscode.WorkspaceFolder,
  config: vscode.DebugConfiguration,
): Promise<vscode.DebugConfiguration> {
  const result = await provider(app).resolveDebugConfiguration(folder, config);
  assert.ok(result, 'a folder holding one runnable project must yield a config, not a refusal');
  return result;
}

/** Assert the provider tolerates `config`; F5 must never surface a TypeError. */
export async function assertResolves(
  app: App,
  folder: vscode.WorkspaceFolder,
  config: vscode.DebugConfiguration,
  why: string,
): Promise<void> {
  // Resolution is async, so a synchronous doesNotThrow would pass on a rejected
  // promise — the exact failure this guards.
  await assert.doesNotReject(
    async () => provider(app).resolveDebugConfiguration(folder, config),
    why,
  );
}

/** Compare two filesystem paths with case/separator normalisation. */
export function assertSamePath(actual: unknown, expected: string, message: string): void {
  assert.strictEqual(comparablePath(String(actual)), comparablePath(expected), message);
}

/** [B05] A resolved config with a falsy `type` is discarded SILENTLY by VS Code. */
function assertLaunchable(resolved: vscode.DebugConfiguration, label: string): void {
  assert.strictEqual(typeof resolved.type, 'string', `${label}: type must be a string`);
  assert.strictEqual(resolved.type, DEBUG_TYPE_ID, `${label}: type must name this debugger`);
  assert.notStrictEqual(resolved.type, '', `${label}: a falsy type is discarded silently`);
  assert.strictEqual(resolved.request, 'launch', `${label}: F5 synthesises a launch request`);
  assert.strictEqual(typeof resolved.name, 'string', `${label}: name must be a string`);
  assert.notStrictEqual(resolved.name, '', `${label}: an unnamed session cannot be shown`);
  assert.strictEqual(resolved.justMyCode, true, `${label}: justMyCode defaults on`);
  assert.strictEqual(typeof resolved.program, 'string', `${label}: a launch names a program`);
}

/**
 * [DEBUG-FEATURES-LAUNCH-NOCONFIG]'s "Synthesized configuration" block lists
 * `console: integratedTerminal`; [DEBUG-FEATURES-LAUNCH-OUTPUT] rule 1 makes it
 * the default — a console app reading stdin is unusable without it.
 */
export function assertSynthesised(resolved: vscode.DebugConfiguration, label: string): void {
  assertLaunchable(resolved, label);
  assert.strictEqual(resolved.name, 'Launch .NET Project', `${label}: the synthesised name`);
  assert.strictEqual(resolved.console, 'integratedTerminal', `${label}: stdin must work`);
}

/**
 * [B06] `dotnet: build` is contributed by the proprietary Microsoft C# extension:
 * on a SharpLsp-only install the pre-launch step fails and no session starts.
 */
export function assertBuildTaskContributed(
  resolved: vscode.DebugConfiguration,
  label: string,
): void {
  assert.notStrictEqual(
    resolved.preLaunchTask,
    'dotnet: build',
    `${label}: 'dotnet: build' belongs to the C# extension, not to SharpLsp`,
  );
  if (resolved.preLaunchTask === undefined) return;
  const task = String(resolved.preLaunchTask);
  const declared: unknown = contributes().taskDefinitions;
  assert.ok(Array.isArray(declared), `${label}: a preLaunchTask needs contributes.taskDefinitions`);
  const types = declared.map((definition) => String(definition?.type));
  const named = task.split(':')[0]?.trim() ?? '';
  const seen = types.join(', ') || '<none>';
  assert.ok(types.includes(named), `${label}: '${task}' is an undeclared task type; have: ${seen}`);
}

/** A launch that saw no usable profile carries neither `env` nor `args`. */
export function assertNoProfileValues(resolved: vscode.DebugConfiguration, label: string): void {
  assert.strictEqual(resolved.env, undefined, `${label}: an unusable profile supplies no env`);
  assert.strictEqual(resolved.args, undefined, `${label}: and no args`);
}

/** Which superseded target frameworks a manifest string still names. */
export function staleFrameworks(text: string): string[] {
  return STALE_FRAMEWORKS.filter((framework) => text.includes(framework));
}

/**
 * How many times `dir` itself is listed while `run` executes. Resolving a launch
 * target lists the project directory, so this measures how often the target was
 * resolved — the only way to tell "once per invocation" from "once per profile"
 * when both produce byte-identical strings.
 */
export async function countScans<T>(
  dir: string,
  run: () => Promise<T>,
): Promise<{ result: T; scans: number }> {
  const original = realFs.readdirSync;
  let scans = 0;
  realFs.readdirSync = ((target: fs.PathLike, options?: unknown): unknown => {
    if (comparablePath(String(target)) === comparablePath(dir)) scans += 1;
    return (original as (t: fs.PathLike, o?: unknown) => unknown)(target, options);
  }) as unknown as typeof fs.readdirSync;
  try {
    return { result: await run(), scans };
  } finally {
    realFs.readdirSync = original;
  }
}

/** Generate configurations for `folder`, typed as the array they must be. */
export async function provideFor(
  app: App,
  folder: vscode.WorkspaceFolder,
): Promise<vscode.DebugConfiguration[]> {
  return provider(app).provideDebugConfigurations(folder);
}

/** The `env` an eligible `Project` launch profile in these suites declares. */
export const PROFILE_ENV: Record<string, string> = { ASPNETCORE_ENVIRONMENT: 'Development' };

/**
 * A configuration the user wrote in launch.json: the three fields every entry has,
 * plus whatever else they added — kept in ONE place so a case states only what it varies.
 */
export function userConfig(
  name: string,
  request: string,
  extra: Record<string, unknown> = {},
): vscode.DebugConfiguration {
  return { type: DEBUG_TYPE_ID, name, request, ...extra };
}

/**
 * Resolve a launch.json stating the project's HAND-PICKED program: the program the
 * user wrote is never rewritten by the resolver, so it must come back verbatim.
 */
export async function resolveExplicitProgram(
  app: App,
  folder: vscode.WorkspaceFolder,
  project: ConsoleProject,
  why: string,
): Promise<vscode.DebugConfiguration> {
  const chosen = handPickedProgram(project);
  const resolved = await resolveConfig(
    app,
    folder,
    userConfig('Mine', 'launch', { program: chosen }),
  );
  assert.strictEqual(resolved.program, chosen, why);
  return resolved;
}

/**
 * What the configuration states itself still beats the profile: `env` merges per
 * key while `args`, being a list, wins whole.
 */
export function assertPresetWins(
  config: vscode.DebugConfiguration,
  envWhy: string,
  argsWhy: string,
): void {
  assert.deepStrictEqual(config.env, { ...PROFILE_ENV, WHICH: 'explicit' }, envWhy);
  assert.deepStrictEqual(config.args, ['kept'], argsWhy);
}

/** The hand-picked program path a hand-written launch.json states — MSBuild never builds it. */
export function handPickedProgram(project: ConsoleProject): string {
  return path.join(project.dir, 'bin', 'Debug', TFM, 'HandPicked.dll');
}

/** `dotnet build` the project and return the assembly path MSBuild would produce. */
export async function buildConsole(project: ConsoleProject): Promise<string> {
  await buildProject(project);
  return builtAssembly(project);
}

/** The harness's scratch dir plus a fresh console project in it, and its recorders. */
export function newConsole(
  harness: Harness,
  name: string,
): {
  tmpDir: string;
  stubs: UiStubs;
  recorder: DebugSessionRecorder;
  project: ConsoleProject;
  folder: vscode.WorkspaceFolder;
} {
  const { project, folder } = consoleProject(harness.tmpDir, name);
  return {
    tmpDir: harness.tmpDir,
    stubs: harness.stubs,
    recorder: harness.recorder,
    project,
    folder,
  };
}

/**
 * The one eligible `Project` profile supplied `env` AND `args`, and the
 * IISExpress profile beside it leaked nothing in — each row with its own reason.
 */
export function assertProfileApplied(
  config: vscode.DebugConfiguration,
  messages: { readonly env: string; readonly args: string; readonly keys: string },
): void {
  // Captured before the deepStrictEqual below: that assertion is a TypeScript
  // assertion function, so it NARROWS `config.env` to the compared shape and a
  // later lookup of a key outside that shape stops compiling.
  const env: Record<string, string> = config.env;
  assert.deepStrictEqual(env, PROFILE_ENV, messages.env);
  assert.deepStrictEqual(config.args, ['--port', '5000'], messages.args);
  assert.deepStrictEqual(Object.keys(env).sort(), ['ASPNETCORE_ENVIRONMENT'], messages.keys);
}

/** A fresh C# console project under `tmpDir`, and the fake folder F5 resolves against. */
export function consoleProject(
  tmpDir: string,
  name: string,
): { project: ConsoleProject; folder: vscode.WorkspaceFolder } {
  const project = writeCSharpConsole(path.join(tmpDir, name), name);
  return { project, folder: fakeFolder(project.dir) };
}

/** The assembly MSBuild produces for `project`: the hard-coded `bin/Debug/<tfm>/` ladder. */
export function builtAssembly(project: ConsoleProject): string {
  return path.join(project.dir, 'bin', 'Debug', TFM, `${project.assemblyName}.dll`);
}
