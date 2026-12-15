// Running a target without a debugger, and building one so it can be debugged.
//
// Implements [DEBUG-FEATURES-LAUNCH-SCRIPT], [DEBUG-FEATURES-LAUNCH-BUILD].
//
// Script and file-based runs are dispatched as a `vscode.Task`, never typed into
// a terminal: `Terminal.sendText` has no read-back, no exit code and no
// cancellation, so a terminal run can neither be observed nor reported. A Task
// exposes its command, its arguments and its process exit code.
import * as fs from 'node:fs';
import { directoryOf, fileNameOf, joinPath } from './paths';
import * as vscode from 'vscode';
import { currentDotnetExecutable, runDotnet } from './dotnet-process';
import { err, ok, type Result } from './result';
import type { FileBasedTarget, ScriptTarget } from './launch-resolver';
import type { App } from './app.js';

/** Task type and source for every run SharpLsp dispatches. */
export const RUN_TASK_TYPE = 'sharplsp-run';
export const RUN_TASK_SOURCE = 'SharpLsp';

/** Where a file-based app's debug build is staged, under the entry file's dir. */
export const ARTIFACTS_DIRNAME = '.sharplsp-run';

/** Told to the user when `.fsx` debugging is asked for. */
export const FSX_DEBUG_MESSAGE =
  'F# scripts cannot be debugged: dotnet fsi emits no assembly or PDB to attach to. Run the script instead.';

/** Told to the user when `.csx` debugging is asked for. */
export const CSX_DEBUG_MESSAGE =
  'C# scripts cannot be debugged: dotnet-script compiles a .csx in memory and emits no assembly or PDB to attach to. Run the script instead.';

/**
 * Why a script target cannot be debugged, in ITS OWN language.
 *
 * A `.csx` told that "F# scripts cannot be debugged" names a language the user
 * is not writing in, so the message reads as a bug rather than an explanation
 * ([DEBUG-FEATURES-LAUNCH-SCRIPT]: each unsupported kind gets a NAMED message).
 */
export function scriptDebugMessage(runner: ScriptTarget['runner']): string {
  return runner === 'fsi' ? FSX_DEBUG_MESSAGE : CSX_DEBUG_MESSAGE;
}

/** Told to the user when a `.csx` run is asked for and no runner resolves. */
export const CSX_TOOL_MESSAGE =
  'Running C# scripts needs the dotnet-script global tool: dotnet tool install -g dotnet-script';

/** Build the argv for running a target without a debugger. */
export function runArgs(target: FileBasedTarget | ScriptTarget): string[] {
  if (target.kind === 'fileBasedApp') {
    // `--file` and never the positional `dotnet run <path>`: inside a directory
    // that holds a project, the positional form runs THE PROJECT and passes the
    // path along as an application argument, launching the wrong program.
    return ['run', '--file', target.file, ...(target.args ?? [])];
  }
  return target.runner === 'fsi' ? ['fsi', '--exec', target.file] : [target.file];
}

/**
 * The executable a target runs under.
 *
 * Exported because this is the one platform-dependent decision on the run path:
 * [DIST-RUNTIME-ACQUIRE] resolves an ABSOLUTE SDK path whose shape differs per
 * host (`C:\...\dotnet.exe` on Windows, `/usr/share/dotnet/dotnet`
 * elsewhere), and a caller that reads the command back off the task must name
 * the CLI identically either way — see `binaryNameOf`. Keeping it private made
 * that branch reachable only from a Windows CI leg.
 */
export function runExecutable(app: App, target: FileBasedTarget | ScriptTarget): string {
  const script = target.kind === 'script' ? target : undefined;
  return script?.runner === 'dotnet-script' ? 'dotnet-script' : currentDotnetExecutable(app);
}

/** A task that runs `target`, ready for `vscode.tasks.executeTask`. */
export function runTask(
  app: App,
  target: FileBasedTarget | ScriptTarget,
  scope: vscode.WorkspaceFolder | vscode.TaskScope,
): vscode.Task {
  const execution = new vscode.ProcessExecution(runExecutable(app, target), runArgs(target), {
    cwd: target.cwd,
    ...(target.kind === 'fileBasedApp' && target.env !== undefined
      ? { env: { ...target.env } }
      : {}),
  });
  const task = new vscode.Task(
    { type: RUN_TASK_TYPE, file: target.file },
    scope,
    `Run ${fileNameOf(target.file)}`,
    RUN_TASK_SOURCE,
    execution,
  );
  task.presentationOptions = {
    reveal: vscode.TaskRevealKind.Always,
    panel: vscode.TaskPanelKind.Dedicated,
  };
  return task;
}

/**
 * Build a project so its output exists before a launch.
 *
 * SharpLsp performs this build itself ([DEBUG-FEATURES-LAUNCH-BUILD] rule 1):
 * naming a `preLaunchTask` of a type it does not contribute aborts F5 with a
 * modal, and a build the user's `debug.onTaskErrors` setting can wave past is
 * not a guarantee that the assembly exists. Exactly one MSBuild process runs.
 */
export async function buildProject(
  app: App,
  projectFile: string,
  framework?: string,
): Promise<Result<void>> {
  // Pinned to the ONE framework the resolver chose. A bare `dotnet build` on a
  // multi-targeted project builds every TFM, which costs time we do not need to
  // spend and produces output for a framework this launch will never run.
  const pinned = framework === undefined ? [] : [`-p:TargetFramework=${framework}`];
  const run = await runDotnet(app, ['build', projectFile, ...pinned], directoryOf(projectFile));
  if (!run.failed) return ok(undefined);
  const reason = run.errorMessage ?? '';
  return err(reason.length > 0 ? reason : run.stderr || run.stdout);
}

/** True when the `dotnet-script` global tool can be found. */
export async function hasDotnetScript(app: App): Promise<boolean> {
  const run = await runDotnet(app, ['tool', 'list', '--global'], process.cwd(), 30_000);
  return !run.failed && run.stdout.includes('dotnet-script');
}

/**
 * Build a file-based app so it can be debugged.
 *
 * `--artifacts-path` is mandatory: the default output lands in a per-platform,
 * SHA-256-keyed runfile cache (`%TEMP%/dotnet/runfile` on Windows,
 * `~/Library/Application Support/dotnet/runfile` on macOS,
 * `$XDG_DATA_HOME/dotnet/runfile` on Linux), so without it the produced assembly
 * has no path a `launch` request could name. MSBuild names the assembly it
 * built (`TargetPath`): the layout under the artifacts path is the SDK's, and it
 * moved between releases (`bin/debug/` on 10.0, `bin/<file>.cs/debug/` on 11.0).
 */
export async function buildFileBasedApp(app: App, file: string): Promise<Result<string>> {
  const artifacts = joinPath(directoryOf(file), ARTIFACTS_DIRNAME);
  const build = [
    'build',
    file,
    '--artifacts-path',
    artifacts,
    '-t:Build',
    '-getProperty:TargetPath',
  ];
  const run = await runDotnet(app, build, directoryOf(file));
  if (run.failed) {
    const reason = run.errorMessage ?? '';
    return err(reason.length > 0 ? reason : run.stderr || run.stdout);
  }
  const produced = run.stdout.trim();
  if (produced.length === 0 || !fs.existsSync(produced)) {
    return err(`Build produced no output for ${fileNameOf(file)}.`);
  }
  return ok(produced);
}
