/**
 * Where the Test Explorer looks, and how it classifies a test name.
 *
 * Split out of `testing.ts` so the controller file stays about the VS Code
 * Testing API wiring and nothing else.
 */

import { directoryOf } from './paths';
import * as vscode from 'vscode';

import { holdsBuildableFile } from './test-mtp-modules';
import type { App } from './app.js';

export { dirOf } from './test-mtp-modules';

/**
 * The paths to enumerate: the loaded solution, else each workspace folder that
 * `dotnet test` can resolve. A folder with no solution or project at its top
 * level (a Rust repo with one C# host three folders down) always fails with
 * MSB1003, so it is no target — enumerating it only paints a false
 * "Test discovery failed" row. [TEST-DISCOVERY-TARGETS]
 */
export function discoveryTargets(app: App): string[] {
  return app.solutionPath.value === undefined
    ? buildWatchTargets(app).filter(holdsBuildableFile)
    : buildWatchTargets(app);
}

/**
 * Where a build can happen: the loaded solution, else every workspace folder. A
 * folder with no project yet still counts, since one may be created and built
 * there before any watcher reports it. [TEST-REACTIVITY-BUILD]
 */
export function buildWatchTargets(app: App): string[] {
  const solution = app.solutionPath.value;
  return solution === undefined
    ? (vscode.workspace.workspaceFolders ?? []).map((folder) => folder.uri.fsPath)
    : [solution];
}

/**
 * The positional argument for a `dotnet test` run: the loaded solution.
 *
 * Without one, `dotnet test` resolves the project from the working directory —
 * and a directory holding more than one project or solution file makes it error
 * out instead of running anything.
 */
export function runTarget(app: App): string | undefined {
  return app.solutionPath.value;
}

/** Working directory for `dotnet test` runs: the loaded solution's folder. */
export function runCwd(app: App): string | undefined {
  const solution = app.solutionPath.value;
  if (solution !== undefined) {
    return directoryOf(solution);
  }
  return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
}

/**
 * The filter ids a run uses. "Run everything, nothing excluded" is how VS Code
 * expresses ▶ on the root of the Testing view; passing NO filter then runs every
 * test in ONE `dotnet test` — instead of N command-line-sized filter batches.
 */
export function filterIdsFor(
  request: vscode.TestRunRequest,
  tests: readonly vscode.TestItem[],
): readonly string[] {
  const unfiltered = request.include === undefined && (request.exclude ?? []).length === 0;
  return unfiltered ? [] : tests.map((test) => test.id);
}
