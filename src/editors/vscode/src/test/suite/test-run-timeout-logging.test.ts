// Test-first regressions for GitHub #705: per-run test timeouts strictly below
// suite timeouts, stdin closure for spawned test processes, never retrying a
// killed run unfiltered, and structured command + TFM logging on start, finish,
// and termination across `dotnet test` and `Run on <tfm>` (`dotnet vstest`).
//
// Covers [NETFX-TEST-PROFILES], [TEST-RUN-TRX], [TEST-FILTER-ESCAPE], and
// [DIST-CI-VSIX-SHARDS-TIMEOUTS].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import {
  DOTNET_TIMEOUT_MS,
  TEST_RUN_TIMEOUT_MS,
  formatCommand,
  runProcess,
} from '../../dotnet-process.js';
import { logFilePath } from '../../log.js';
import {
  earnsUnfilteredRetry,
  mergeRuns,
  outcomeOf,
  runTests,
  type TestRunOutcome,
} from '../../test-execution.js';
import { runAssemblies } from '../../test-framework-runs.js';
import { FrameworkIndex } from '../../test-frameworks.js';
import { mergeKeepingFailures, mergeOutcomes } from '../../test-mtp-run.js';
import {
  createSolution,
  projectXml,
  warmDiscovery,
  writeProject,
  XUNIT_PACKAGES,
} from './dotnet-project-kit';
import { pollUntilResult, removeDirRecursive } from './test-helpers';
import {
  DOTNET_CLI_MS,
  FAST_MS,
  FIXTURE_BUILD_MS,
  REAL_REPO_MS,
  REAL_REPO_WARMUP_MS,
} from './test-timeouts';

/** Read every line appended to SharpLsp's file log since `offset` bytes. */
function logSince(offset: number): string[] {
  const file = logFilePath();
  if (!fs.existsSync(file)) return [];
  const raw = fs.readFileSync(file);
  if (raw.length <= offset) return [];
  return raw.subarray(offset).toString('utf8').split(/\r?\n/u);
}

/** Current byte length of the SharpLsp file log. */
function logOffset(): number {
  const file = logFilePath();
  return fs.existsSync(file) ? fs.statSync(file).size : 0;
}

/** Poll the SharpLsp file log until a line matching `predicate` flushes to disk. */
async function awaitLogLine(
  offset: number,
  predicate: (line: string) => boolean,
  what: string,
): Promise<string[]> {
  return await pollUntilResult(
    async () => logSince(offset).filter(predicate),
    (lines) => lines.length > 0,
    5_000,
    50,
    what,
  );
}

/** Parse every structured JSON payload logged for `event` after `offset`. */
function jsonEvents(lines: readonly string[], event: string): Record<string, unknown>[] {
  const events: Record<string, unknown>[] = [];
  for (const line of lines) {
    const start = line.indexOf('{');
    if (start < 0) continue;
    try {
      const parsed: unknown = JSON.parse(line.slice(start));
      if (
        typeof parsed === 'object' &&
        parsed !== null &&
        (parsed as Record<string, unknown>)['event'] === event
      ) {
        events.push(parsed as Record<string, unknown>);
      }
    } catch {
      // Non-JSON log line.
    }
  }
  return events;
}

suite('Test run timeout ceiling and command/TFM logging (#705)', () => {
  test('TEST_RUN_TIMEOUT_MS sits strictly below REAL_REPO_MS / 2 and formatCommand bounds long filters', function () {
    this.timeout(FAST_MS);
    assert.ok(
      TEST_RUN_TIMEOUT_MS < DOTNET_TIMEOUT_MS,
      `per-run timeout (${TEST_RUN_TIMEOUT_MS}ms) must sit strictly below DOTNET_TIMEOUT_MS (${DOTNET_TIMEOUT_MS}ms)`,
    );
    assert.ok(
      TEST_RUN_TIMEOUT_MS < REAL_REPO_WARMUP_MS,
      `per-run timeout (${TEST_RUN_TIMEOUT_MS}ms) must sit strictly below REAL_REPO_WARMUP_MS (${REAL_REPO_WARMUP_MS}ms)`,
    );
    assert.ok(
      TEST_RUN_TIMEOUT_MS * 2 < REAL_REPO_MS,
      `two back-to-back runs (${TEST_RUN_TIMEOUT_MS * 2}ms) must fit under REAL_REPO_MS (${REAL_REPO_MS}ms)`,
    );
    assert.ok(
      TEST_RUN_TIMEOUT_MS >= 120_000,
      `per-run timeout must still allow real multi-target builds, got ${TEST_RUN_TIMEOUT_MS}ms`,
    );

    const shortCmd = formatCommand('/usr/local/bin/dotnet', [
      'test',
      'FSharp.GitReader.Tests.fsproj',
      '--framework',
      'net48',
      '--filter',
      'FullyQualifiedName=Ns.Class.Test',
    ]);
    assert.strictEqual(
      shortCmd,
      'dotnet test FSharp.GitReader.Tests.fsproj --framework net48 --filter FullyQualifiedName=Ns.Class.Test',
    );

    const longFilter = `FullyQualifiedName=${'A'.repeat(200)}`;
    const boundedDotnet = formatCommand('C:\\Program Files\\dotnet\\dotnet.exe', [
      'test',
      'App.fsproj',
      '--filter',
      longFilter,
      '--logger',
      'trx',
    ]);
    assert.strictEqual(
      boundedDotnet,
      `dotnet test App.fsproj --filter <${longFilter.length} chars> --logger trx`,
    );

    const boundedVstest = formatCommand('dotnet', [
      'vstest',
      'bin/Debug/net48/App.dll',
      `--TestCaseFilter:${longFilter}`,
      '--logger:trx',
    ]);
    assert.strictEqual(
      boundedVstest,
      `dotnet vstest bin/Debug/net48/App.dll --TestCaseFilter:<${longFilter.length} chars> --logger:trx`,
    );

    const index = new FrameworkIndex([
      {
        name: 'FSharp.GitReader.Tests',
        path: '/repo/bin/Debug/net48/FSharp.GitReader.Tests.dll',
        names: ['GitReader.Tests.GlobTests.t1'],
        frameworks: [
          {
            framework: 'net48',
            path: '/repo/bin/Debug/net48/FSharp.GitReader.Tests.dll',
            names: ['GitReader.Tests.GlobTests.t1'],
          },
          {
            framework: 'net9.0',
            path: '/repo/bin/Debug/net9.0/FSharp.GitReader.Tests.dll',
            names: [],
          },
          {
            framework: 'net10.0',
            path: '/repo/bin/Debug/net10.0/FSharp.GitReader.Tests.dll',
            names: ['GitReader.Tests.GlobTests.t1'],
          },
        ],
      },
    ]);
    assert.deepStrictEqual(
      index.frameworksForIds(['GitReader.Tests.GlobTests.t1']),
      ['net48', 'net9.0', 'net10.0'],
      'frameworksForIds returns listed and unlisted frameworks in framework order',
    );
    assert.deepStrictEqual(index.frameworksForIds([]), ['net48', 'net9.0', 'net10.0']);
    assert.deepStrictEqual(index.frameworksForIds(['Unknown.Test']), []);
  });

  test('runProcess logs the command on timeout kill and closes stdin so children never hang on EOF', async function () {
    this.timeout(DOTNET_CLI_MS);
    const cwd = os.tmpdir();
    const mark = logOffset();
    const nodeEnv = { env: { ELECTRON_RUN_AS_NODE: '1' } };
    const timedOut = await runProcess(
      process.execPath,
      ['-e', 'setTimeout(() => {}, 30000)', '--', '--framework', 'net48'],
      cwd,
      250,
      undefined,
      nodeEnv,
    );
    assert.strictEqual(timedOut.killed, true, 'hung child is killed on timeout');
    assert.strictEqual(timedOut.failed, true, 'killed child is failed');
    assert.strictEqual(timedOut.exitCode, undefined, 'killed child has no exit code');
    assert.ok(
      timedOut.errorMessage?.includes('timed out after 250ms'),
      `error names timeout: ${String(timedOut.errorMessage)}`,
    );
    const killLines = await awaitLogLine(
      mark,
      (line) => line.includes('Terminating') && line.includes('timed out after 250ms'),
      'termination log naming the command line',
    );
    assert.ok(
      killLines.some((line) => line.includes('cmd=') && line.includes('--framework net48')),
      `termination log must include cmd and TFM flag; got: ${killLines.join('\n')}`,
    );

    const stdinRun = await runProcess(
      process.execPath,
      ['-e', "process.stdin.on('end', () => process.exit(0)); process.stdin.resume();"],
      cwd,
      5_000,
      undefined,
      nodeEnv,
    );
    assert.strictEqual(stdinRun.failed, false, `stdin EOF must exit cleanly: ${stdinRun.stderr}`);
    assert.strictEqual(stdinRun.killed, false, 'stdin EOF child must not time out');
    assert.strictEqual(stdinRun.exitCode, 0);
  });

  test('killed runs never trigger an unfiltered retry and preserve killed across outcome merges', function () {
    this.timeout(FAST_MS);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-705-trx-'));
    try {
      const killedOutcome = outcomeOf(
        {
          stdout: '',
          stderr: '',
          failed: true,
          killed: true,
          exitCode: undefined,
          errorMessage: 'dotnet was terminated: timed out after 240000ms',
        },
        dir,
        new Set(),
        240_000,
      );
      assert.strictEqual(killedOutcome.killed, true, 'outcomeOf records killed=true');
      const withRefusal: TestRunOutcome = {
        ...killedOutcome,
        runInfos: [{ outcome: 'Error', text: 'Unexpected Word in selection expression' }],
      };
      assert.strictEqual(
        earnsUnfilteredRetry(withRefusal, ['Ns.C.t1'], {}),
        false,
        'a killed run must never earn a second unfiltered retry',
      );
      const normalOutcome = outcomeOf(
        {
          stdout: '',
          stderr: '',
          failed: false,
          killed: false,
          exitCode: 0,
          errorMessage: undefined,
        },
        dir,
        new Set(),
        10,
      );
      assert.strictEqual(normalOutcome.killed, false);
      assert.strictEqual(mergeRuns(killedOutcome, normalOutcome).killed, true);
      assert.strictEqual(mergeOutcomes(normalOutcome, killedOutcome).killed, true);
      assert.strictEqual(mergeKeepingFailures(normalOutcome, killedOutcome).killed, true);
    } finally {
      removeDirRecursive(dir);
    }
  });

  test('real F# project: runTests and runAssemblies log structured TFM, command, duration, and announcedTfms', async function () {
    this.timeout(FIXTURE_BUILD_MS);
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-705-fs-'));
    try {
      const fsDir = path.join(root, 'FsLogTests');
      fs.mkdirSync(fsDir, { recursive: true });
      const fsProj = writeProject(
        fsDir,
        'FsLogTests.fsproj',
        projectXml(XUNIT_PACKAGES, 'Tests.fs'),
        'Tests.fs',
        'module FsLogTests.Checks\nopen Xunit\n[<Fact>]\nlet ``logs tfm and cmd`` () = Assert.Equal(4, 2 + 2)\n',
      );
      const sln = await createSolution(root, 'LogSuite', [fsProj]);
      await warmDiscovery(sln, root);

      const testId = 'FsLogTests.Checks.logs tfm and cmd';
      const mark = logOffset();
      const testOutcome = await runTests([testId], root, {
        target: fsProj,
        frameworks: ['net10.0'],
      });
      assert.strictEqual(testOutcome.results.get(testId)?.outcome, 'passed', testOutcome.output);
      assert.strictEqual(testOutcome.killed, false);

      const fwOutcome = await runAssemblies(['net10.0'], [testId], root, { target: fsProj }, [
        fsProj,
      ]);
      assert.strictEqual(fwOutcome.results.get(testId)?.outcome, 'passed', fwOutcome.output);
      assert.strictEqual(fwOutcome.killed, false);

      const lines = await awaitLogLine(
        mark,
        (line) =>
          line.includes('"event":"frameworkRun"') &&
          line.includes('"phase":"vstest"') &&
          line.includes('"state":"finished"'),
        'structured testRun and frameworkRun events',
      );
      const allLines = logSince(mark);
      const testEvents = jsonEvents(allLines, 'testRun');
      const startedTest = testEvents.find((e) => e['state'] === 'started');
      const finishedTest = testEvents.find((e) => e['state'] === 'finished');
      assert.ok(startedTest, `testRun started event missing from ${lines.join('\n')}`);
      assert.ok(finishedTest, 'testRun finished event logged');
      assert.deepStrictEqual(startedTest['frameworks'], ['net10.0']);
      assert.ok(
        typeof startedTest['command'] === 'string' &&
          startedTest['command'].includes('dotnet test'),
        `testRun started command: ${String(startedTest['command'])}`,
      );
      assert.strictEqual(startedTest['timeoutMs'], TEST_RUN_TIMEOUT_MS);
      assert.strictEqual(finishedTest['killed'], false);
      assert.ok(
        Array.isArray(finishedTest['announcedTfms']) &&
          finishedTest['announcedTfms'].includes('net10.0'),
        `testRun finished announcedTfms: ${JSON.stringify(finishedTest['announcedTfms'])}`,
      );

      const fwEvents = jsonEvents(allLines, 'frameworkRun');
      const buildStart = fwEvents.find((e) => e['phase'] === 'build' && e['state'] === 'started');
      const vstestStart = fwEvents.find((e) => e['phase'] === 'vstest' && e['state'] === 'started');
      const vstestEnd = fwEvents.find((e) => e['phase'] === 'vstest' && e['state'] === 'finished');
      assert.deepStrictEqual(buildStart?.['frameworks'], ['net10.0']);
      assert.strictEqual(buildStart?.['timeoutMs'], TEST_RUN_TIMEOUT_MS);
      assert.deepStrictEqual(vstestStart?.['frameworks'], ['net10.0']);
      assert.ok(
        typeof vstestStart?.['command'] === 'string' &&
          vstestStart['command'].includes('dotnet vstest'),
        `vstest started command: ${String(vstestStart?.['command'])}`,
      );
      assert.strictEqual(vstestStart?.['timeoutMs'], TEST_RUN_TIMEOUT_MS);
      assert.strictEqual(vstestEnd?.['killed'], false);
      assert.strictEqual(typeof vstestEnd?.['durationMs'], 'number');
    } finally {
      removeDirRecursive(root);
    }
  });
});
