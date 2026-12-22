/**
 * Project rows as VS Code PAINTS them while reloads run back to back on a mixed
 * F# and C# solution (GitHub #743): every row spins while its project restores
 * and stops once its language settles, however many reloads and tree refreshes
 * ran before. Implements [SE-LOADING-FEEDBACK] and [PERF-PROGRESSIVE-LOAD].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import type { App } from '../../app.js';
import { CMD_REFRESH_EXPLORER, VIEW_SOLUTION_EXPLORER } from '../../constants.js';
import { normalizePath } from '../../paths.js';
import * as state from '../../state.js';
import { liveApp } from './app-kit.js';
import { connectWorkbench, type PaintedRow, type WorkbenchPage } from './painted-tree-kit.js';
import {
  closeAllEditors,
  EXTENSION_ID,
  pollUntilResult,
  removeDirRecursive,
  sleep,
} from './test-helpers';
import { LSP_RESPONSE_MS, LSP_SWEEP_MS, SETTLE_MS, SIDECAR_COLD_MS } from './test-timeouts';

const FSHARP = ['FsCore', 'FsTests', 'FsTools'] as const;
const CSHARP = ['CsApp', 'CsCore', 'CsTests', 'CsTools'] as const;

/** The reloads one project edit caused in the report. */
const BURSTS = 7;

const SDK = '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0';

interface Fixture {
  readonly solution: string;
  readonly projects: readonly { readonly name: string; readonly path: string }[];
}

function writeSolution(root: string): Fixture {
  const write = (name: string, extension: string, source: string, items: string): string => {
    fs.mkdirSync(path.join(root, name));
    const project = path.join(root, name, `${name}${extension}`);
    fs.writeFileSync(project, `${SDK}</TargetFramework></PropertyGroup>${items}</Project>\n`);
    fs.writeFileSync(path.join(root, name, extension === '.fsproj' ? 'Lib.fs' : 'Lib.cs'), source);
    return project;
  };
  const compile = '<ItemGroup><Compile Include="Lib.fs" /></ItemGroup>';
  const projects = [
    ...FSHARP.map((name) => ({
      name,
      path: write(name, '.fsproj', `module ${name}.Lib\n\nlet value = 1\n`, compile),
    })),
    ...CSHARP.map((name) => ({
      name,
      path: write(name, '.csproj', `namespace ${name};\n\npublic sealed class Thing {}\n`, ''),
    })),
  ];
  const solution = path.join(root, 'Painted.slnx');
  const entries = projects.map(
    ({ path: file }) => `  <Project Path="${path.relative(root, file)}" />`,
  );
  fs.writeFileSync(solution, `<Solution>\n${entries.join('\n')}\n</Solution>\n`);
  return { solution, projects };
}

/** What the manifest says about the views sharing the explorer's container. */
interface ContributedViews {
  readonly contributes: { readonly views: Record<string, readonly { readonly id: string }[]> };
}

/**
 * Hide the views below the Solution Explorer, or show them again: VS Code paints
 * only the rows that fit, and this suite reads every project row.
 */
async function toggleViewsBelow(): Promise<void> {
  const manifest = vscode.extensions.getExtension(EXTENSION_ID)?.packageJSON as
    ContributedViews | undefined;
  assert.ok(manifest, `${EXTENSION_ID} is installed in the test host`);
  const views = manifest.contributes.views['sharplsp-explorer'] ?? [];
  const below = views.filter(({ id }) => id !== VIEW_SOLUTION_EXPLORER);
  assert.ok(below.length > 0, 'other views share the container');
  for (const { id } of below) {
    await vscode.commands.executeCommand(`${id}.toggleVisibility`);
  }
}

suite('Painted project rows [SE-LOADING-FEEDBACK] (#743)', () => {
  let app: App;
  let page: WorkbenchPage;
  let root: string;
  let fixture: Fixture;

  suiteSetup(async function () {
    this.timeout(SIDECAR_COLD_MS);
    app = await liveApp();
    root = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-painted-')));
    fixture = writeSolution(root);
    await vscode.commands.executeCommand(`${VIEW_SOLUTION_EXPLORER}.focus`);
    await toggleViewsBelow();
    page = await connectWorkbench();
    await vscode.commands.executeCommand('sharplsp.openSolution', fixture.solution);
    await pollUntilResult(
      () => Promise.resolve(app.loadProgress.peek()),
      (progress) =>
        progress?.solutionPath.endsWith('Painted.slnx') === true &&
        progress.languages.get('csharp')?.phase === 'ready' &&
        progress.languages.get('fsharp')?.phase === 'ready',
      SIDECAR_COLD_MS,
      undefined,
      'both compilers to load the solution',
    );
    await settled('the first load');
  });

  suiteTeardown(async function () {
    this.timeout(LSP_SWEEP_MS);
    page.close();
    await toggleViewsBelow();
    await closeAllEditors();
    const folder = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    assert.ok(folder, 'the fixture workspace is open');
    await vscode.commands.executeCommand(
      'sharplsp.openSolution',
      path.join(folder, 'TestFixtures.sln'),
    );
    removeDirRecursive(root);
  });

  /** Report `phase` for the C# compiler, as the host's notification does. */
  function report(
    phase: state.LoadProgressNotification['phase'],
    project?: string,
    done = 1,
  ): void {
    state.recordLoadProgress(app, {
      solutionPath: fixture.solution,
      language: 'csharp',
      phase,
      ...(project !== undefined ? { project } : {}),
      done,
      total: fixture.projects.length,
    });
  }

  /** The C# restore announces every project, F# ones included. */
  function restoring(): void {
    fixture.projects.forEach((project, index) => {
      report('restoring', project.path, index + 1);
    });
  }

  /** Only the C# projects load in the C# compiler. */
  function loaded(): void {
    fixture.projects
      .filter(({ path: file }) => file.endsWith('.csproj'))
      .forEach((project, index) => {
        report('loaded', project.path, index + 1);
      });
  }

  /** Wait until every project row is painted as `matches`, and answer the rows. */
  async function painted(
    matches: (row: PaintedRow) => boolean,
    waitingFor: string,
  ): Promise<readonly PaintedRow[]> {
    const names = fixture.projects.map(({ path: file }) => `(${path.basename(file)})`);
    const rows = await pollUntilResult(
      async () => (await page.rows()).filter(({ label }) => names.some((n) => label.endsWith(n))),
      (current) => current.length === names.length && current.every(matches),
      SETTLE_MS,
      undefined,
      waitingFor,
    );
    assert.deepEqual(
      rows.map(({ label }) => label).sort(),
      fixture.projects.map(({ name, path: file }) => `${name} (${path.basename(file)})`).sort(),
      `${waitingFor}: each project is painted once`,
    );
    return rows;
  }

  async function settled(after: string): Promise<void> {
    await painted(
      (row) => row.icon === 'project' && !row.spinning && row.description === '',
      `every row to settle after ${after}`,
    );
  }

  async function spinning(during: string): Promise<void> {
    await painted(
      (row) => row.icon === 'loading' && row.spinning && row.description === 'restoring…',
      `every row to spin during ${during}`,
    );
  }

  /** Show a project's symbols the way a user does: open one of its files. */
  async function showSymbols(name: string, file: string): Promise<void> {
    await vscode.window.showTextDocument(vscode.Uri.file(path.join(root, name, file)));
    const project = fixture.projects.find((candidate) => candidate.name === name);
    assert.ok(project, `${name} is in the solution`);
    await pollUntilResult(
      () => Promise.resolve(app.projectSymbols.peek().get(normalizePath(project.path))?.kind),
      (kind) => kind === 'loaded',
      LSP_RESPONSE_MS,
      undefined,
      `${name}'s symbols`,
    );
  }

  test('rows stop spinning after back-to-back reloads', async function () {
    this.timeout(LSP_SWEEP_MS);
    for (let burst = 1; burst <= BURSTS; burst += 1) {
      restoring();
      loaded();
      report('ready');
    }
    await settled(`${BURSTS.toString()} reloads in one turn`);

    restoring();
    await spinning('a restore left running');
    loaded();
    report('ready');
    await settled('the restore that was left running');

    restoring();
    await spinning('a restore that will fail');
    report('failed');
    await painted(
      (row) => row.icon === 'warning' && !row.spinning && row.description === 'load failed',
      'every row to show the failure',
    );
    restoring();
    report('ready');
    await settled('the reload that recovered');
  });

  test('rows settle whenever a refresh lands around the last ready', async function () {
    this.timeout(LSP_SWEEP_MS);
    await showSymbols('FsCore', 'Lib.fs');
    for (const before of [0, 5, 40, 120, 250]) {
      restoring();
      await sleep(before);
      const refreshed = vscode.commands.executeCommand(CMD_REFRESH_EXPLORER);
      loaded();
      report('ready');
      await refreshed;
      await settled(`a refresh ${before.toString()}ms into the restore`);

      restoring();
      await vscode.commands.executeCommand(CMD_REFRESH_EXPLORER);
      await sleep(before);
      report('ready');
      await settled(`a ready ${before.toString()}ms after the refresh`);
    }
  });

  for (const [name, file] of [
    ['FsCore', 'Lib.fs'],
    ['CsCore', 'Lib.cs'],
  ] as const) {
    test(`rows stop spinning when the tree is refreshed mid-reload with ${name} open`, async function () {
      this.timeout(LSP_SWEEP_MS);
      await showSymbols(name, file);
      await settled(`${name}'s symbols arrived`);

      for (let burst = 1; burst <= BURSTS; burst += 1) {
        restoring();
        await spinning(`restore ${burst.toString()}`);
        await vscode.commands.executeCommand(CMD_REFRESH_EXPLORER);
        await spinning(`restore ${burst.toString()}, once refreshed`);
        loaded();
        report('ready');
        await settled(`reload ${burst.toString()}`);
      }
      assert.equal(app.loadProgress.peek()?.languages.get('csharp')?.phase, 'ready');
    });
  }
});
