/**
 * `csharp.solution_path` settles which solution a workspace opens. The server
 * opens it before any document; the extension must show the SAME one and never
 * ask which of the workspace's solutions to load. Asking anyway let one wrong
 * pick point the Solution Explorer and the Test Explorer at a fixture solution
 * while the server had the real one open — an empty Testing view.
 * Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH], [SE-SOLUTION].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import type { LanguageClient } from 'vscode-languageclient/node';
import { configuredSolution, findSolutions } from '../../solution.js';
import { clear } from '../../state.js';
import {
  activation,
  assertSameFiles,
  configurationClient,
  NO_COMPILERS as BASE,
  WorkspaceMemory,
} from './solution-loader-kit';
import { removeDirRecursive } from './test-helpers';
import { DEBUG_TEST_MS } from './test-timeouts';
import { installUiStubs, type UiStubs } from './ui-stubs';
import { testApp } from './app-kit.js';

suite('A configured solution is loaded without asking [SE-SOLUTION]', () => {
  const app = testApp();
  let stubs: UiStubs;
  setup(() => {
    stubs = installUiStubs();
  });
  teardown(() => {
    stubs.restore();
  });

  test('a delayed startup setting cannot replace a manual selection', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-startup-selection-'));
    const configured = path.join(root, 'Configured.slnx');
    const manual = path.join(root, 'Manual.slnx');
    for (const file of [configured, manual]) fs.writeFileSync(file, '<Solution />');
    clear(app);
    let releaseConfiguration = (): void => undefined;
    const pending = new Promise<void>((release) => {
      releaseConfiguration = release;
    });
    const calls: string[] = [];
    const client = {
      clientOptions: {},
      sendRequest: async (method: string) => {
        calls.push(method);
        if (method === 'sharplsp/configuration') {
          await pending;
          return { csharp: { solution_path: configured } };
        }
        return { success: true, languages: [] };
      },
    } as unknown as LanguageClient;
    const rendered: string[] = [];
    const memory = new WorkspaceMemory();
    const loader = activation(app, memory, rendered, client);
    try {
      const startup = loader.selectAndLoad();
      assert.deepEqual(calls, ['sharplsp/configuration']);
      await loader.open(manual);
      assertSameFiles(rendered, [manual], 'the manual command opens while startup is pending');

      releaseConfiguration();
      await startup;
      assertSameFiles(
        rendered,
        [manual],
        'the delayed default leaves the manual selection visible',
      );
      assertSameFiles(
        [app.solutionPath.peek(), memory.get<string>('sharplsp.solution')],
        [manual, manual],
        'the active and remembered paths both stay manual',
      );
      assert.deepEqual(calls, ['sharplsp/configuration', 'sharplsp/loadSolution']);
    } finally {
      releaseConfiguration();
      clear(app);
      removeDirRecursive(root);
    }
  });

  test('csharp.solution_path beats the picker and a remembered pick; a stale one does neither', async function () {
    this.timeout(DEBUG_TEST_MS);
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-solution-'));
    const toml = path.join(root, 'sharplsp.toml');
    const appProject = path.join(root, 'app', 'App.sln');
    const other = path.join(root, 'other', 'Other.slnx');
    for (const file of [appProject, other]) {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, '');
    }
    fs.writeFileSync(toml, BASE);
    const client = configurationClient(root);
    // Every pick is dismissed, so each time a loader asks it lands here.
    const asked: unknown[] = [];
    try {
      await client.start();
      assert.ok((await findSolutions()).length >= 2, 'the premise: several solutions to ask about');

      // 1 — nothing configured: the user is asked, and dismissing loads nothing.
      const unconfigured: string[] = [];
      assert.strictEqual(await configuredSolution(app, client), undefined, 'no setting, no choice');
      await activation(app, new WorkspaceMemory(), unconfigured, client, asked).selectAndLoad();
      assert.strictEqual(asked.length, 1, 'an unconfigured workspace asks once');
      assert.deepStrictEqual(unconfigured, [], 'a dismissed pick loads nothing');

      // 2 — a relative entry resolves against the server's root; nobody is asked.
      fs.writeFileSync(toml, `${BASE}solution_path = "app/App.sln"\n`);
      const memory = new WorkspaceMemory();
      const configured: string[] = [];
      const selection = await configuredSolution(app, client);
      assertSameFiles(
        [selection?.path],
        [appProject],
        'the relative entry is the file under the root',
      );
      assert.strictEqual(selection?.name, 'App.sln', 'named by its own file');
      await activation(app, memory, configured, client, asked).selectAndLoad();
      assert.strictEqual(asked.length, 1, 'a configured workspace never asks');
      assertSameFiles(configured, [appProject], 'the configured solution is the one loaded');

      // 3 — an absolute entry that moves the setting beats what step 2 remembered.
      fs.writeFileSync(toml, `${BASE}solution_path = ${JSON.stringify(other)}\n`);
      const moved: string[] = [];
      await activation(app, memory, moved, client, asked).selectAndLoad();
      assert.strictEqual(asked.length, 1, 'a moved setting never asks either');
      assert.deepStrictEqual(moved, [other], 'the setting wins over the remembered solution');
      assert.strictEqual((await configuredSolution(app, client))?.name, 'Other.slnx');

      // 4 — a stale entry is no choice: the remembered solution, else the picker.
      fs.writeFileSync(toml, `${BASE}solution_path = "gone/Gone.sln"\n`);
      const stale: string[] = [];
      assert.strictEqual(
        await configuredSolution(app, client),
        undefined,
        'a missing file is no choice',
      );
      await activation(app, memory, stale, client, asked).selectAndLoad();
      assert.deepStrictEqual(stale, [other], 'the remembered solution stands in');
      assert.strictEqual(asked.length, 1, 'and still nobody is asked');
      await activation(app, new WorkspaceMemory(), stale, client, asked).selectAndLoad();
      assert.strictEqual(asked.length, 2, 'with nothing remembered the user is asked again');
      assert.deepStrictEqual(stale, [other], 'and a dismissed pick loads nothing more');
    } finally {
      if (client.isRunning()) await client.stop();
      removeDirRecursive(root);
    }
  });
});
