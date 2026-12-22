// Test-first regressions for GitHub #697 (repeated failing buildCompleted
// discovery loop), lazy per-test-project source locations (#563), and
// centralized Test Explorer Signals (pi10 V12-V19).
// Implements [TEST-REACTIVITY-BUILD], [TEST-GOTO-SOURCE], [TEST-STATUS-LENS],
// [TEST-COVERAGE], and [VSCODE-REACTIVITY-STATE].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { State, type LanguageClient } from 'vscode-languageclient/node';
import * as state from '../../state.js';
import { loadDetailedCoverage, parseCoberturaXml } from '../../test-coverage.js';
import { TestStatusLensProvider } from '../../test-lens.js';
import { withSourceLocations } from '../../test-source-locations.js';
import type { TestListing } from '../../test-listing-model.js';
import {
  createSolution,
  dotnet,
  projectXml,
  writeProject,
  XUNIT_PACKAGES,
} from './dotnet-project-kit';
import {
  activateTestExplorer,
  activateWithScratch,
  collectLeafIds,
  pollUntilDiscovered,
  teardownFixtureSolution,
} from './test-explorer-kit';
import { removeDirRecursive, mustHave } from './test-helpers';
import { FIXTURE_BUILD_MS } from './test-timeouts';
import { testApp } from './app-kit.js';

const LIBRARY_COUNT = 118;

function makeRange(line: number): state.LspRange {
  return { start: { line, character: 0 }, end: { line: line + 2, character: 1 } };
}

/**
 * Append a line to a project's own log every time MSBuild runs its `VSTest` target
 * (`dotnet test --list-tests`), giving an exact real-process invocation count. One log per
 * project: MSBuild builds projects in parallel, and Windows refuses two writers of one file.
 */
function writeVsTestCounter(root: string): string {
  const logs = path.join(root, 'vstest-runs');
  fs.mkdirSync(logs);
  fs.writeFileSync(
    path.join(root, 'Directory.Build.targets'),
    '<Project>\n' +
      '  <Target Name="SharpLspCountVsTest" BeforeTargets="VSTest">\n' +
      `    <WriteLinesToFile File="${path.join(logs, '$(MSBuildProjectName).log')}" Lines="$(MSBuildProjectName)" Overwrite="false" />\n` +
      '  </Target>\n' +
      '</Project>\n',
  );
  return logs;
}

function vsTestRuns(logs: string): string[] {
  return fs
    .readdirSync(logs)
    .flatMap((name) => fs.readFileSync(path.join(logs, name), 'utf8').split(/\r?\n/u))
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

suite('Test Discovery Backoff (#697), Lazy Source Locations (#563), and Test Signals', () => {
  const app = testApp();
  let tmpRoot = '';

  setup(() => {
    tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-697-'));
    state.clear(app);
  });

  teardown(() => {
    state.clear(app);
    app.client.value = undefined;
    removeDirRecursive(tmpRoot);
  });

  test('#697: failing noBuild discovery on unbuilt F#+C# solution skips unchanged repeats, throttles rapid failing churn, and recovers on real build', async function () {
    this.timeout(FIXTURE_BUILD_MS);
    const { api, root } = await activateWithScratch('slsp-697-');
    try {
      const fsDir = path.join(root, 'FsUnbuilt');
      const csDir = path.join(root, 'CsUnbuilt');
      fs.mkdirSync(fsDir, { recursive: true });
      fs.mkdirSync(csDir, { recursive: true });

      const fsProj = writeProject(
        fsDir,
        'FsUnbuilt.fsproj',
        projectXml(XUNIT_PACKAGES, 'Tests.fs'),
        'Tests.fs',
        'module FsUnbuilt.Tests\nopen Xunit\n[<Fact>]\nlet Adds () = Assert.Equal(4, 2 + 2)\n',
      );
      const csProj = writeProject(
        csDir,
        'CsUnbuilt.csproj',
        projectXml(XUNIT_PACKAGES),
        'Tests.cs',
        'namespace CsUnbuilt;\npublic class Tests\n{\n    [Xunit.Fact] public void Adds() => Xunit.Assert.Equal(4, 2 + 2);\n}\n',
      );
      const logs = writeVsTestCounter(root);
      const slnPath = await createSolution(root, 'UnbuiltSidecars', [fsProj, csProj]);
      // Restore once WITHOUT building Debug so obj/ exists (like SharpLsp.Sidecars.sln)
      // while bin/Debug/*.dll is absent — reproducing the exact `Tests.dll is invalid` error.
      await dotnet(['restore', slnPath], root);
      await api.explorerProvider.loadSolution(slnPath);
      await api.testController.whenIdle();

      // Interaction 1: first noBuild sweep (the path buildCompleted runs) fails once.
      await api.testController.discover(true);
      await api.testController.whenIdle();
      const afterFirst = vsTestRuns(logs).length;
      assert.ok(
        afterFirst >= 1,
        `initial noBuild sweep should invoke VSTest once; got ${String(afterFirst)}`,
      );

      // Interaction 2: 3 more noBuild sweeps with UNCHANGED outputs MUST NOT re-run VSTest!
      for (let i = 0; i < 3; i++) {
        await api.testController.discover(true);
        await api.testController.whenIdle();
      }
      assert.strictEqual(
        vsTestRuns(logs).length,
        afterFirst,
        'repeated noBuild discovery on unchanged failing outputs must not re-run dotnet test',
      );

      // Interaction 3: unrelated output churn inside bin/Debug triggers at most ONE retry,
      // and an immediate second churn while still failing is throttled by exponential backoff.
      const binDir = path.join(csDir, 'bin', 'Debug', 'net10.0');
      fs.mkdirSync(binDir, { recursive: true });
      fs.writeFileSync(path.join(binDir, 'Unrelated.dll'), 'v1');
      await api.testController.discover(true);
      await api.testController.whenIdle();
      const afterFirstChurn = vsTestRuns(logs).length;
      assert.ok(afterFirstChurn > afterFirst, 'changed output stamp allows a fresh retry');

      // Immediate second churn within backoff window must be throttled.
      fs.writeFileSync(path.join(binDir, 'Unrelated.dll'), 'v2-longer');
      await api.testController.discover(true);
      await api.testController.whenIdle();
      assert.strictEqual(
        vsTestRuns(logs).length,
        afterFirstChurn,
        'rapid repeated failing churn must be throttled by exponential backoff',
      );

      // Interaction 4: manual full discovery (`discover(false)`) bypasses backoff, builds
      // both F# and C# projects, clears failure state, and discovers both tests.
      await api.testController.discover(false);
      await api.testController.whenIdle();
      const discovered = collectLeafIds(api.testController.items);
      assert.ok(
        discovered.includes('FsUnbuilt.Tests.Adds'),
        `F# test discovered: ${discovered.join(', ')}`,
      );
      assert.ok(
        discovered.includes('CsUnbuilt.Tests.Adds'),
        `C# test discovered: ${discovered.join(', ')}`,
      );

      // Interaction 5: after recovery, a real rebuild immediately triggers host buildCompleted
      // and populates the new F# test without manual discovery.
      fs.writeFileSync(
        path.join(fsDir, 'Tests.fs'),
        'module FsUnbuilt.Tests\nopen Xunit\n[<Fact>]\nlet Adds () = Assert.Equal(4, 2 + 2)\n[<Fact>]\nlet Subtracts () = Assert.Equal(1, 3 - 2)\n',
      );
      await dotnet(['build', slnPath, '--no-restore'], root);
      const refreshed = await pollUntilDiscovered(
        api.testController,
        ['FsUnbuilt.Tests.Subtracts'],
        30_000,
      );
      assert.ok(
        refreshed.includes('FsUnbuilt.Tests.Subtracts'),
        'new F# test discovered after rebuild',
      );
    } finally {
      await teardownFixtureSolution(api, root, removeDirRecursive);
    }
  });

  test('#563: withSourceLocations uses lazy workspaceSymbols and fetches projectSymbols ONLY for test projects', async () => {
    const slnPath = path.join(tmpRoot, 'Big120.slnx');
    const fsTestDir = path.join(tmpRoot, 'FsTests');
    const csTestDir = path.join(tmpRoot, 'CsTests');
    const fsProjPath = path.join(fsTestDir, 'FsTests.fsproj');
    const csProjPath = path.join(csTestDir, 'CsTests.csproj');
    const fsSource = path.join(fsTestDir, 'MathTests.fs');
    const csSource = path.join(csTestDir, 'CalcTests.cs');

    const libs = Array.from({ length: LIBRARY_COUNT }, (_, i) => {
      const name = `Lib${String(i).padStart(3, '0')}`;
      return { name, path: path.join(tmpRoot, name, `${name}.csproj`), symbols: [] };
    });
    const allProjects: state.ProjectNode[] = [
      { name: 'FsTests', path: fsProjPath, symbols: [] },
      { name: 'CsTests', path: csProjPath, symbols: [] },
      ...libs,
    ];

    const workspaceCalls: Record<string, unknown>[] = [];
    const projectCalls: string[] = [];
    const fakeClient = {
      state: State.Running,
      sendRequest: async (method: string, params: Record<string, unknown>) => {
        if (method === 'sharplsp/workspaceSymbols') {
          workspaceCalls.push(params);
          return {
            projects: allProjects,
            solutionFolders: [],
          } satisfies state.WorkspaceSymbolsResponse;
        }
        if (method === 'sharplsp/projectSymbols') {
          const project = String(params['project']);
          projectCalls.push(project);
          if (project === fsProjPath) {
            return {
              name: 'FsTests',
              path: fsProjPath,
              symbols: [
                {
                  file: fsSource,
                  symbols: [
                    {
                      name: 'FsTests.MathTests',
                      kind: 'Module',
                      detail: null,
                      access: null,
                      range: makeRange(0),
                      selectionRange: makeRange(0),
                      children: [
                        {
                          name: 'adds two numbers',
                          kind: 'Function',
                          detail: null,
                          access: null,
                          range: makeRange(4),
                          selectionRange: makeRange(5),
                          children: [],
                        },
                      ],
                    },
                  ],
                },
              ],
            } satisfies state.ProjectNode;
          }
          if (project === csProjPath) {
            return {
              name: 'CsTests',
              path: csProjPath,
              symbols: [
                {
                  file: csSource,
                  symbols: [
                    {
                      name: 'CsTests',
                      kind: 'Namespace',
                      detail: null,
                      access: null,
                      range: makeRange(0),
                      selectionRange: makeRange(0),
                      children: [
                        {
                          name: 'CalcTests',
                          kind: 'Class',
                          detail: null,
                          access: 'public',
                          range: makeRange(2),
                          selectionRange: makeRange(2),
                          children: [
                            {
                              name: 'Adds',
                              kind: 'Method',
                              detail: null,
                              access: 'public',
                              range: makeRange(6),
                              selectionRange: makeRange(7),
                              children: [],
                            },
                          ],
                        },
                      ],
                    },
                  ],
                },
              ],
            } satisfies state.ProjectNode;
          }
          throw new Error(`Must never fetch non-test library project: ${project}`);
        }
        throw new Error(`Unexpected LSP method: ${method}`);
      },
    } as unknown as LanguageClient;

    app.client.value = fakeClient;
    const listing: TestListing = {
      names: ['FsTests.MathTests.adds two numbers', 'CsTests.CalcTests.Adds'],
      ok: true,
      warnings: [],
      byAssembly: [
        {
          name: 'FsTests',
          path: path.join(fsTestDir, 'bin', 'Debug', 'net10.0', 'FsTests.dll'),
          names: ['FsTests.MathTests.adds two numbers'],
        },
        {
          name: 'CsTests',
          path: path.join(csTestDir, 'bin', 'Debug', 'net10.0', 'CsTests.dll'),
          names: ['CsTests.CalcTests.Adds'],
        },
      ],
    };

    const located = await withSourceLocations(app, slnPath, listing);
    assert.strictEqual(workspaceCalls.length, 1, 'sent 1 lazy workspaceSymbols request');
    assert.deepStrictEqual(workspaceCalls[0], { solution: slnPath, lazy: true });
    assert.deepStrictEqual(
      [...projectCalls].sort(),
      [csProjPath, fsProjPath].sort(),
      'fetched projectSymbols ONLY for the 2 test projects, never the 118 libraries',
    );
    assert.deepStrictEqual(located.locations?.get('FsTests.MathTests.adds two numbers'), {
      file: fsSource,
      line: 6,
    });
    assert.deepStrictEqual(located.locations?.get('CsTests.CalcTests.Adds'), {
      file: csSource,
      line: 8,
    });
    assert.strictEqual(located.byAssembly[0]?.projectFile, fsProjPath);
    assert.strictEqual(located.byAssembly[1]?.projectFile, csProjPath);
  });

  test('V14/V15/V19: TestStatusLensProvider and Cobertura coverage details react via centralized Signals', async () => {
    const api = await activateTestExplorer();
    const lens = new TestStatusLensProvider(app, api.testController);
    let lensRefreshes = 0;
    const sub = lens.onDidChangeCodeLenses(() => {
      lensRefreshes += 1;
    });
    try {
      const reportPath = path.join(tmpRoot, 'coverage.cobertura.xml');
      const srcPath = path.join(tmpRoot, 'Sample.cs');
      fs.writeFileSync(srcPath, 'class Sample { int F() => 1; }\n');
      fs.writeFileSync(
        reportPath,
        `<?xml version="1.0"?><coverage><packages><package><classes><class filename="${srcPath}"><lines><line number="1" hits="3" /></lines></class></classes></package></packages></coverage>`,
      );
      const parsed = parseCoberturaXml(app, reportPath);
      assert.strictEqual(parsed.length, 1);
      const details = loadDetailedCoverage(app, mustHave(parsed[0], 'parsed[0]'));
      assert.strictEqual(details.length, 1);

      // Running a nonexistent single test with cleared solution records a result and notifies lens.
      api.explorerProvider.clear();
      await api.testController.runSingle('Demo.Tests.Sample', tmpRoot);
      assert.ok(lensRefreshes >= 1, 'result update fires CodeLens invalidation reactively');
      assert.strictEqual(api.testController.getResult('Demo.Tests.Sample')?.outcome, 'notRun');
    } finally {
      sub.dispose();
      lens.dispose();
    }
  });
});
