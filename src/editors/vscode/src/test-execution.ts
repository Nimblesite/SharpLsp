/**
 * Running tests: one `dotnet test` invocation, per-test results back.
 *
 * The Test Explorer previously spawned a separate `dotnet test` PER SELECTED
 * TEST and decided the outcome from whether the console summary contained
 * `Passed!`. Running a class of twenty tests therefore paid twenty restores and
 * builds — minutes on a warm Linux box, long past any sane timeout on Windows —
 * and every skipped test was reported as a failure. This module runs the whole
 * selection once and reads the per-test outcomes out of the TRX report.
 *
 * `--logger trx` is deliberately used WITHOUT `LogFileName`: a solution runs one
 * VSTest session per project, and a fixed file name makes each session overwrite
 * the previous one, so all but the last project's results are lost. Left to
 * auto-name, VSTest writes `<name>.trx`, `<name>[1].trx`, … and every file in
 * the results directory is read back.
 *
 * Implements [TEST-RUN-TRX] and [TEST-FILTER-ESCAPE].
 */

import * as fs from 'node:fs';
import * as os from 'node:os';
import { testConfigurationArgs } from './test-configuration';
import { joinPath } from './paths';
import type * as vscode from 'vscode';
import {
  DOTNET_TIMEOUT_MS,
  currentDotnetExecutable,
  formatCommand,
  runDotnet,
  type DotnetHooks,
  type DotnetRun,
} from './dotnet-process.js';
import { info } from './log.js';
import { parseAnnouncedFrameworks } from './test-discovery.js';
import { runTarget } from './test-targets.js';
import {
  filterBatches,
  filterExpression,
  msbuildArgument,
  nunitSelectionArgs,
} from './test-filter.js';
import { parseFailureMessage, parseRunSummary, type TestRunSummary } from './test-run-output.js';
import { isRunError, refusedSelection, type TrxRunInfo, type TrxTestResult } from './test-trx.js';
import { collectReport, trxFiles } from './test-trx-collect.js';
import { removeDirRecursive } from './utils.js';
import type { App } from './app.js';

/** What one `dotnet test` invocation produced. */
export interface TestRunOutcome {
  /** Per-test results keyed by fully-qualified name. Empty when nothing ran. */
  readonly results: ReadonlyMap<string, TrxTestResult>;
  /** The console summary counts, when `dotnet test` printed one. */
  readonly summary: TestRunSummary | undefined;
  /** Set when the invocation itself failed — build error, missing SDK, timeout. */
  readonly failure: string | undefined;
  /** Run-level messages VSTest recorded, outside any individual test. */
  readonly runInfos: readonly TrxRunInfo[];
  /** True when the selection had to be re-run WITHOUT `--filter` to get results. */
  readonly retriedUnfiltered: boolean;
  /** True when the underlying process was terminated by timeout, overflow, or cancellation. */
  readonly killed?: boolean;
  /** Wall-clock time of the whole invocation, including restore and build. */
  readonly durationMs: number;
  /** Combined stdout/stderr, for the extension log. */
  readonly output: string;
}

/** Optional knobs for {@link runTests}. */
export interface TestRunOptions {
  /** Also collect Cobertura coverage into `resultsDirectory`. */
  readonly coverage?: boolean;
  /** Where TRX (and coverage) land. A fresh temp directory when omitted. */
  readonly resultsDirectory?: string;
  /**
   * The solution or project to run, passed positionally. Without it `dotnet
   * test` resolves the target from `cwd`, which errors out when the directory
   * holds more than one project or solution file.
   */
  readonly target?: string;
  readonly timeoutMs?: number;
  /** Target frameworks targeted by this run, recorded in structured logs (#705). */
  readonly frameworks?: readonly string[];
  /**
   * The caller's ⏹. Aborting it KILLS the `dotnet test` process tree — the whole
   * selection runs in one invocation, so without this Stop could not prevent a
   * single selected test from running once the batch had started.
   */
  readonly signal?: AbortSignal;
  /**
   * Environment and live-output extensions for the `dotnet test` child. A test
   * DEBUG run sets `VSTEST_HOST_DEBUG=1` and watches the output for the waiting
   * test host's pid announcement while the process is still running.
   * Spec: [DEBUG-FEATURES-TESTS].
   */
  readonly hooks?: DotnetHooks;
  /**
   * A Debug-profile run: every test host WAITS for a debugger. An MTP module
   * then runs without `--report-trx`, whose host controller would wait too.
   * Spec: [TEST-MTP-DEBUG].
   */
  readonly debug?: boolean;
}

/**
 * `dotnet test --filter` args restricted to `tests`, or no filter at all when
 * the selection is empty (which is how VS Code expresses "run everything").
 */
export function buildFilterArgs(tests: readonly { readonly id: string }[]): string[] {
  if (tests.length === 0) return [];
  return ['--filter', filterExpression(tests.map((test) => test.id))];
}

/** Everything one batched `dotnet test` invocation needs. */
export interface RunInvocation {
  /** The ids the run filters on — empty means "run everything". */
  readonly filterIds: readonly string[];
  readonly cwd: string;
  readonly token: vscode.CancellationToken;
  readonly coverage: boolean;
  /** Where TRX and coverage land; a private temp directory when absent. */
  readonly resultsDirectory: string | undefined;
  /** Discovered target frameworks for this selection, for structured logs (#705). */
  readonly frameworks?: readonly string[];
}

/**
 * Whether ⏹ has been pressed. A CALL, not a property read: the flag is re-read
 * after every `await`, and a property read would be narrowed to `false` by an
 * earlier check that the awaited work is precisely what invalidates.
 */
export function cancelled(token: vscode.CancellationToken): boolean {
  return token.isCancellationRequested;
}

/** The knobs one batched, cancellable run hands to `dotnet test`. */
export function runOptions(app: App, request: RunInvocation, signal: AbortSignal): TestRunOptions {
  const target = runTarget(app);
  return {
    coverage: request.coverage,
    signal,
    ...(request.resultsDirectory === undefined
      ? {}
      : { resultsDirectory: request.resultsDirectory }),
    ...(target === undefined ? {} : { target }),
    ...(request.frameworks === undefined ? {} : { frameworks: request.frameworks }),
  };
}

/** Run `testIds` (all tests when empty) in `cwd` and report per-test outcomes. */
export async function runTests(
  app: App,
  testIds: readonly string[],
  cwd: string,
  options: TestRunOptions = {},
): Promise<TestRunOutcome> {
  const owned = options.resultsDirectory === undefined;
  const resultsDirectory = options.resultsDirectory ?? freshTempDir();
  try {
    return await runInto(app, testIds, cwd, resultsDirectory, options);
  } finally {
    if (owned) removeDirRecursive(resultsDirectory);
  }
}

/** A private, empty directory for one run's TRX output. */
function freshTempDir(): string {
  return fs.mkdtempSync(joinPath(os.tmpdir(), 'sharplsp-trx-'));
}

/**
 * The invocation, plus a single recovery attempt per batch.
 *
 * A selection whose filter would exceed the Windows command-line ceiling is
 * split into batches (see `filterBatches`) — 816 selected tests used to reach
 * `spawn` as ONE ~73 000-character argument and die with `spawn ENAMETOOLONG`
 * before `dotnet` ever ran. Batches run sequentially and merge, so ⏹ and the
 * TRX collection both keep their per-invocation meaning.
 *
 * A test adapter can REJECT the `--filter` expression rather than merely
 * matching nothing: the NUnit adapter's own filter parser refuses any
 * fully-qualified name containing a space, which is every idiomatic F# backtick
 * test (`Unexpected Word 'on' at position 43 in selection expression`). The run
 * then reports no result for a test that is perfectly runnable, and the Testing
 * view shows a phantom failure. TRX records that refusal as a run-level
 * `RunInfo` with `outcome="Error"`, so when it happens the batch is re-run with
 * the selection in NUnit's own language, which can quote such a name. Running
 * the whole project instead would start tests nobody selected (#705).
 */
async function runInto(
  app: App,
  testIds: readonly string[],
  cwd: string,
  resultsDirectory: string,
  options: TestRunOptions,
): Promise<TestRunOutcome> {
  // [] means "run everything" — a single unfiltered invocation, as before.
  const batches = testIds.length === 0 ? [[]] : filterBatches(testIds);
  let merged: TestRunOutcome | undefined;
  for (const batch of batches) {
    // ⏹ between batches: stop starting new invocations; what already ran is a
    // truncated account the caller drops (see `cancelled` re-checks upstream).
    if (options.signal?.aborted === true) break;
    const one = await runBatch(app, batch, cwd, resultsDirectory, options);
    merged = merged === undefined ? one : mergeRuns(merged, one);
  }
  return (
    merged ?? {
      results: new Map(),
      summary: undefined,
      failure:
        options.signal?.aborted === true ? 'Run cancelled before any batch started' : undefined,
      runInfos: [],
      retriedUnfiltered: false,
      durationMs: 0,
      output: '',
    }
  );
}

/** One filter batch: the invocation, plus its recovery from a refused filter. */
async function runBatch(
  app: App,
  testIds: readonly string[],
  cwd: string,
  resultsDirectory: string,
  options: TestRunOptions,
): Promise<TestRunOutcome> {
  const filtered = await invoke(app, byFilter(testIds), cwd, resultsDirectory, options);
  if (!earnsUnfilteredRetry(filtered, testIds, options)) return filtered;
  const retry = byNunitSelection(testIds);
  return mergeRuns(filtered, await invoke(app, retry, cwd, resultsDirectory, options));
}

/** How one invocation names its tests; `nunit` is the retry after a refused filter. */
interface RunSelection {
  readonly phase: 'filtered' | 'unfiltered' | 'nunit';
  readonly filter: readonly string[];
  /** Run settings, which end the command line. */
  readonly settings: readonly string[];
}

function byFilter(testIds: readonly string[]): RunSelection {
  return {
    phase: testIds.length === 0 ? 'unfiltered' : 'filtered',
    filter: buildFilterArgs(testIds.map((id) => ({ id }))).map(msbuildArgument),
    settings: [],
  };
}

function byNunitSelection(testIds: readonly string[]): RunSelection {
  const settings = nunitSelectionArgs(testIds, 'test');
  return { phase: settings.length === 0 ? 'unfiltered' : 'nunit', filter: [], settings };
}

/** One `dotnet test` invocation into `resultsDirectory`. */
async function invoke(
  app: App,
  selection: RunSelection,
  cwd: string,
  resultsDirectory: string,
  options: TestRunOptions,
): Promise<TestRunOutcome> {
  fs.mkdirSync(resultsDirectory, { recursive: true });
  const before = new Set(trxFiles(resultsDirectory));
  const args = [
    ...runArgs(selection.filter, resultsDirectory, options),
    ...(await testConfigurationArgs(app, options.target ?? cwd)),
    ...selection.settings,
  ];
  const timeoutMs = options.timeoutMs ?? DOTNET_TIMEOUT_MS;
  const meta = testRunMeta(app, selection.phase, cwd, args, options, timeoutMs);
  info(app, JSON.stringify({ event: 'testRun', state: 'started', ...meta }));
  const started = Date.now();
  const run = await runDotnet(app, args, cwd, timeoutMs, options.signal, options.hooks);
  const durationMs = Date.now() - started;
  logTestRunFinished(app, meta, run, durationMs);
  return outcomeOf(run, resultsDirectory, before, durationMs);
}

/** Structured fields identifying one `dotnet test` invocation (#705). */
interface TestRunMeta {
  readonly phase: RunSelection['phase'];
  readonly target: string;
  readonly frameworks: readonly string[];
  readonly command: string;
  readonly timeoutMs: number;
}

function testRunMeta(
  app: App,
  phase: RunSelection['phase'],
  cwd: string,
  args: readonly string[],
  options: TestRunOptions,
  timeoutMs: number,
): TestRunMeta {
  return {
    phase,
    target: options.target ?? cwd,
    frameworks: options.frameworks ?? [],
    command: formatCommand(currentDotnetExecutable(app), args),
    timeoutMs,
  };
}

function logTestRunFinished(app: App, meta: TestRunMeta, run: DotnetRun, durationMs: number): void {
  const announcedTfms = [...new Set(parseAnnouncedFrameworks(run.stdout).values())];
  info(
    app,
    JSON.stringify({
      event: 'testRun',
      state: 'finished',
      ...meta,
      announcedTfms,
      durationMs,
      failed: run.failed,
      killed: run.killed,
      exitCode: run.exitCode,
    }),
  );
}

/**
 * One finished VSTest invocation — `dotnet test` or `dotnet vstest` — read back:
 * the TRX reports it created, its console summary, and its process failure.
 */
export function outcomeOf(
  run: DotnetRun,
  resultsDirectory: string,
  before: ReadonlySet<string>,
  durationMs: number,
): TestRunOutcome {
  const output = `${run.stdout}\n${run.stderr}`;
  const report = collectReport(resultsDirectory, before);
  return {
    results: report.results,
    summary: parseRunSummary(output),
    failure: runFailure(run.failed, run.killed, run.errorMessage, output, report.results.size),
    runInfos: report.runInfos,
    retriedUnfiltered: false,
    killed: run.killed,
    durationMs,
    output,
  };
}

/**
 * True when `filtered` earns its ONE retry without `--filter` ([TEST-FILTER-ESCAPE]). A
 * stopped run never does. A DEBUG run does only when the adapter's own message
 * says it refused the filter: a stopped or crashed host is no refused filter,
 * and retrying it would start another waiting host ([DEBUG-FEATURES-TESTS]).
 * The retry's host waits like the first, and the Debug profile attaches to it.
 */
export function earnsUnfilteredRetry(
  filtered: TestRunOutcome,
  testIds: readonly string[],
  options: TestRunOptions,
): boolean {
  if (filtered.killed === true || options.signal?.aborted === true) return false;
  if (options.debug === true && !filtered.runInfos.some(refusedSelection)) return false;
  return needsUnfilteredRetry(filtered, testIds);
}

/** True when an adapter refused the filter and swallowed a selected test with it. */
export function needsUnfilteredRetry(run: TestRunOutcome, testIds: readonly string[]): boolean {
  if (testIds.length === 0) return false;
  if (!run.runInfos.some(isRunError)) return false;
  return testIds.some((id) => !run.results.has(id));
}

/** Prefer the retry's results; keep everything the first run proved. */
export function mergeRuns(filtered: TestRunOutcome, unfiltered: TestRunOutcome): TestRunOutcome {
  const results = new Map(filtered.results);
  for (const [name, result] of unfiltered.results) {
    results.set(name, result);
  }
  return {
    results,
    summary: unfiltered.summary ?? filtered.summary,
    failure: results.size > 0 ? undefined : (unfiltered.failure ?? filtered.failure),
    runInfos: [...filtered.runInfos, ...unfiltered.runInfos],
    retriedUnfiltered: true,
    killed: filtered.killed === true || unfiltered.killed === true,
    durationMs: filtered.durationMs + unfiltered.durationMs,
    output: `${filtered.output}\n${unfiltered.output}`,
  };
}

/** The argument vector for one run. */
function runArgs(
  filter: readonly string[],
  resultsDirectory: string,
  options: TestRunOptions,
): string[] {
  return [
    'test',
    ...(options.target === undefined ? [] : [options.target]),
    ...filter,
    '--logger',
    'trx',
    '--results-directory',
    resultsDirectory,
    '--nologo',
    ...(options.coverage === true ? ['--collect:XPlat Code Coverage'] : []),
  ];
}

/**
 * A process-level failure worth surfacing. A non-zero exit with per-test results
 * is just "some tests failed", which the results themselves already say.
 */
function runFailure(
  failed: boolean,
  killed: boolean,
  errorMessage: string | undefined,
  output: string,
  resultCount: number,
): string | undefined {
  if (killed) return `dotnet test was killed (timeout or signal): ${errorMessage ?? 'no detail'}`;
  if (!failed || resultCount > 0) return undefined;
  // A failed build has no TRX error block. Keep its diagnostics. [TEST-BUILD-GRAPH]
  const detail = output.trim().slice(-2_000);
  return (
    parseFailureMessage(output) ??
    (detail.length === 0
      ? (errorMessage ?? 'dotnet test failed')
      : `${errorMessage ?? 'dotnet test failed'}\n${detail}`)
  );
}
