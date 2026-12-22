// Covers [VSCODE-REACTIVITY-WATCHERS] (project-dependencies watcher).
//
// Reproduces the Windows crash where deleting a tracked project's directory
// fired the node FSWatcher's async 'error' event (EPERM) with no listener
// attached, raising an uncaught exception that killed the extension host —
// and with it, entire e2e runs (suite teardowns delete fixture trees while
// watchers are live). Drives the REAL store against a REAL csproj on disk:
// the watcher, the deletion, and the signal update are all real.
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { samePath } from '../../paths.js';
import { clear, prepareSolutionSwitch } from '../../state.js';
import { SolutionExplorerProvider } from '../../tree.js';
import { removeDirRecursive } from './test-helpers';
import {
  ensureAllTracked,
  ensureTracked,
  initProjectDepsStore,
  resetForTests,
} from '../../project-deps-store.js';
import { COMMAND_MS, SETTLE_MS } from './test-timeouts';
import { testApp } from './app-kit.js';

const CSPROJ = `<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>
  <ItemGroup><PackageReference Include="Newtonsoft.Json" Version="13.0.4" /></ItemGroup>
</Project>
`;

async function pollUntil(check: () => boolean, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (check()) return true;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return check();
}

suite('Project-deps node watcher survives project dir deletion', () => {
  const app = testApp();
  suiteSetup(() => {
    resetForTests(app);
    // Minimal real-shaped context: the store only pushes onto `subscriptions`.
    const context = { subscriptions: [] } as unknown as vscode.ExtensionContext;
    initProjectDepsStore(app, context);
  });

  suiteTeardown(() => {
    resetForTests(app);
  });

  test('changing the selected projects releases external dependency watchers', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-watch-solutions-'));
    const project = (name: string): { name: string; path: string; symbols: [] } => {
      const file = path.join(dir, `${name}.csproj`);
      fs.writeFileSync(file, CSPROJ);
      return { name, path: file, symbols: [] };
    };
    const first = project('First');
    const shared = project('Shared');
    const second = project('Second');
    const workspace = vscode.workspace as {
      createFileSystemWatcher: typeof vscode.workspace.createFileSystemWatcher;
    };
    const originalCreateWatcher = workspace.createFileSystemWatcher;
    let ipcWatchersCreated = 0;
    workspace.createFileSystemWatcher = (...args) => {
      ipcWatchersCreated += 1;
      return originalCreateWatcher(...args);
    };
    const provider = new SolutionExplorerProvider(app);
    let fullRebuilds = 0;
    const renders = provider.onDidChangeTreeData((node) => {
      if (node === undefined) fullRebuilds += 1;
    });
    try {
      prepareSolutionSwitch(app, path.join(dir, 'Selected.slnx'));
      app.symbolsState.value = { kind: 'loaded', response: { projects: [first, shared] } };
      assert.strictEqual(
        ipcWatchersCreated,
        0,
        'external projects never spawn per-project VS Code IPC FileSystemWatchers',
      );
      const snapshot = app.projectDependencies.peek().get(shared.path);
      assert.ok(snapshot !== undefined);
      assert.ok(app.projectDependencies.peek().has(first.path));

      const beforeRefresh = fullRebuilds;
      app.symbolsState.value = { kind: 'loaded', response: { projects: [shared, second] } };
      await Promise.resolve();
      assert.equal(fullRebuilds - beforeRefresh, 1, 'a changed project list repaints once');
      assert.ok(
        !app.projectDependencies.peek().has(first.path),
        'the removed project was released',
      );
      assert.strictEqual(app.projectDependencies.peek().get(shared.path), snapshot);
      assert.ok(app.projectDependencies.peek().has(second.path));

      const beforeDiskEdit = fullRebuilds;
      for (const item of [first, second]) {
        fs.writeFileSync(item.path, CSPROJ.replace('13.0.4', '13.0.5'));
      }
      assert.ok(
        await pollUntil(
          () =>
            app.projectDependencies.peek().get(second.path)?.nugetPackages[0]?.version === '13.0.5',
          SETTLE_MS,
        ),
      );
      assert.ok(fullRebuilds > beforeDiskEdit, 'a disk edit still updates the tree');
      assert.ok(!app.projectDependencies.peek().has(first.path), 'old file events stay ignored');
      clear(app);
      assert.ok(!app.projectDependencies.peek().has(shared.path));
      assert.ok(!app.projectDependencies.peek().has(second.path));
    } finally {
      workspace.createFileSystemWatcher = originalCreateWatcher;
      clear(app);
      renders.dispose();
      provider.dispose();
      removeDirRecursive(dir);
    }
  });

  test('deleting a watched project directory neither crashes the host nor leaves it tracked', async function () {
    this.timeout(COMMAND_MS + 5_000);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-watch-'));
    const projectPath = path.join(dir, 'Deleted.csproj');
    fs.writeFileSync(projectPath, CSPROJ);

    const parsed = ensureTracked(app, projectPath);
    assert.strictEqual(
      parsed.nugetPackages.length,
      1,
      'tracked project parses its PackageReference',
    );
    assert.ok(
      app.projectDependencies.value.has(projectPath),
      'project is tracked after ensureTracked',
    );

    // Delete the tree out from under the node fs.watch. On Windows this fires
    // the watcher's async 'error' (EPERM); without an 'error' listener Node
    // raises it as an uncaught exception, which mocha attributes to this test.
    removeDirRecursive(dir);

    const removed = await pollUntil(
      () => !app.projectDependencies.value.has(projectPath),
      SETTLE_MS,
    );
    assert.ok(removed, 'deleted project must be dropped from projectDependencies');
    assert.ok(!fs.existsSync(projectPath), 'fixture tree really was deleted');
    assert.ok(!fs.existsSync(dir), 'and so was the directory that held it');

    // Interaction 2 — the drop is COMPLETE. A key left behind with an
    // undefined value is a tree row that renders blank and offers build and
    // debug actions against a file that no longer exists.
    assert.ok(
      !app.projectDependencies.value.has(projectPath),
      'no key remains for the deleted project',
    );
    assert.ok(
      ![...app.projectDependencies.value.keys()].some((key) => key.includes('Deleted.csproj')),
      'and none under any spelling of its path',
    );

    // Interaction 3 — the HOST survives. Deleting a watched tree fires an
    // async EPERM on Windows; without an error listener Node raises it as an
    // uncaught exception and takes the extension host with it. Proving the
    // store still works after the deletion is the only way to see that.
    const survivor = path.join(os.tmpdir(), 'sharplsp-watch-survivor');
    fs.mkdirSync(survivor, { recursive: true });
    const survivorPath = path.join(survivor, 'Survivor.csproj');
    fs.writeFileSync(survivorPath, CSPROJ);
    try {
      const stillWorks = ensureTracked(app, survivorPath);
      assert.strictEqual(
        stillWorks.nugetPackages.length,
        1,
        'the store still parses a project after a watched tree vanished',
      );
      assert.ok(app.projectDependencies.value.has(survivorPath), 'and still tracks it');
      assert.strictEqual(app.projectDependencies.value.size, 1, 'holding only the survivor');
    } finally {
      removeDirRecursive(survivor);
    }
  });

  test('tracking a known project does not hide an edit the watcher missed', async function () {
    this.timeout(SETTLE_MS + 5_000);
    resetForTests(app);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-watch-missed-'));
    const projectPath = path.join(dir, 'Missed.csproj');
    const workspace = vscode.workspace as {
      getWorkspaceFolder: typeof vscode.workspace.getWorkspaceFolder;
    };
    const getWorkspaceFolder = workspace.getWorkspaceFolder;
    try {
      fs.writeFileSync(projectPath, CSPROJ);
      const readVersion = (): string | undefined =>
        app.projectDependencies.peek().get(projectPath)?.nugetPackages[0]?.version;
      ensureTracked(app, projectPath);
      assert.strictEqual(readVersion(), '13.0.4');

      // No watcher is attached yet. A tree rebuild tracks the same project
      // before the guard gets a chance to notice the changed file.
      fs.writeFileSync(projectPath, CSPROJ.replace('13.0.4', '13.0.5'));
      const modified = new Date(Date.now() - 5_000);
      fs.utimesSync(projectPath, modified, modified);
      ensureAllTracked(app, [projectPath]);
      assert.strictEqual(readVersion(), '13.0.4', 'tracking alone keeps the existing snapshot');

      // Model a missed native event: the path is outside the workspace glob,
      // and the runtime sees it as covered, so no individual watcher is attached.
      const workspaceFolder = vscode.workspace.workspaceFolders?.[0];
      assert.ok(workspaceFolder !== undefined);
      workspace.getWorkspaceFolder = (uri) =>
        samePath(uri.fsPath, projectPath) ? workspaceFolder : getWorkspaceFolder(uri);
      const context = { subscriptions: [] } as unknown as vscode.ExtensionContext;
      initProjectDepsStore(app, context);
      const updated = await pollUntil(() => readVersion() === '13.0.5', SETTLE_MS);
      assert.ok(updated, 'the mtime guard recovers the missed edit without a refresh command');
      assert.strictEqual(app.projectDependencies.peek().size, 1);
    } finally {
      workspace.getWorkspaceFolder = getWorkspaceFolder;
      resetForTests(app);
      removeDirRecursive(dir);
    }
  });
});
