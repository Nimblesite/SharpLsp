/**
 * Turning one `dotnet test` invocation's results into what the user sees:
 * VS Code test-run states, the status-lens cache, and attached coverage.
 *
 * Split out of `testing.ts` so the controller file stays about Testing-API
 * wiring. Implements [TEST-RUN-TRX] and [TEST-COVERAGE].
 */

import * as fs from 'node:fs';
import { joinPath } from './paths';
import * as vscode from 'vscode';
import { info } from './log';
import { findCoberturaFiles, mergeCoberturaReports } from './test-coverage';
import { ownedBy, type MtpRunPlan } from './test-listing-model';
import { perFrameworkFailures, type FrameworkIndex } from './test-frameworks';
import type { TestOutcome } from './test-run-output';
import type { TrxTestResult } from './test-trx';
import { removeDirRecursive, singleLine } from './utils';
import type { App } from './app.js';

/** Writes one result into the controller's status-lens cache. */
export type CacheWriter = (testId: string, result: CachedTestResult) => void;

/** The slice of a `dotnet test` invocation's outcome that reporting reads. */
interface ReportableOutcome {
  readonly results: ReadonlyMap<string, TrxTestResult>;
  readonly failure: string | undefined;
  /** The runner's own console, stdout and stderr. */
  readonly output: string;
}

/** Cached result for a single test, keyed by fully qualified name. */
export interface CachedTestResult {
  /** How the run ended, as VS Code's Testing API models it. */
  readonly outcome: TestOutcome;
  /** True only for a genuine pass — a SKIP is not a pass and not a failure. */
  readonly passed: boolean;
  readonly duration?: number | undefined;
  readonly message?: string | undefined;
}

/** Sub-directory of the solution folder where a coverage run drops artefacts. */
export const COVERAGE_DIR = '.sharplsp-coverage';

/**
 * Translate a TRX result into the cache's shape.
 *
 * The cached message is flattened onto ONE line, because the cache exists to
 * feed the status LENS ([TEST-STATUS-LENS]) and a lens title is one line. The
 * raw `TrxTestResult` is what the Testing view's failure pane is built from
 * (see {@link reportOutcome}), so the expected/actual block keeps its layout
 * exactly where there is room to render it.
 */
export function cachedFrom(result: TrxTestResult, frameworks?: FrameworkIndex): CachedTestResult {
  const failure = result.outcome === 'failed' ? 'Test failed' : undefined;
  const text = result.message === undefined ? failure : singleLine(result.message);
  const failing = frameworks === undefined ? undefined : perFrameworkFailures(result, frameworks);
  const named = failing?.map((each) => each.framework).join(', ');
  const message = named === undefined || named === '' ? text : `[${named}] ${text ?? ''}`;
  return {
    outcome: result.outcome,
    passed: result.outcome === 'passed',
    duration: result.durationMs,
    message,
  };
}

/**
 * Map one invocation's TRX results onto the run — and, through `cache`, onto
 * the status-lens cache. A DEBUG run passes NO cache writer: its outcomes are
 * distorted by the debugging itself (a session stopped mid-test reports
 * nothing), so the last real run's cached result must stand.
 */
export function reportOutcome(
  app: App,
  run: vscode.TestRun,
  tests: readonly vscode.TestItem[],
  outcome: ReportableOutcome,
  cache: CacheWriter | undefined,
  frameworks?: FrameworkIndex,
): void {
  if (outcome.failure !== undefined) {
    info(app, 'Test run failed');
  }
  appendRunOutput(run, outcome.output);
  reportResults(run, tests, outcome, cache, frameworks);
}

/** `text` as the results terminal needs it: CRLF line breaks, ending in one. */
export function terminalText(text: string): string {
  const lines = text.split('\n').map((line) => (line.endsWith('\r') ? line.slice(0, -1) : line));
  return `${lines.join('\r\n')}\r\n`;
}

/**
 * The runner's own console as the run's output, owned by no test: where NUnit's
 * progress, xUnit's diagnostic messages and a build error are printed
 * ([TEST-RUN-OUTPUT]).
 */
function appendRunOutput(run: vscode.TestRun, output: string): void {
  const text = output.trim();
  if (text !== '') run.appendOutput(terminalText(text));
}

/** Map the outcome onto each test, logging nothing. */
function reportResults(
  run: vscode.TestRun,
  tests: readonly vscode.TestItem[],
  outcome: ReportableOutcome,
  cache: CacheWriter | undefined,
  frameworks?: FrameworkIndex,
): void {
  for (const test of tests) {
    const result = outcome.results.get(test.id);
    if (result === undefined) {
      reportMissing(run, test, outcome, cache);
      continue;
    }
    cache?.(test.id, cachedFrom(result, frameworks));
    reportResult(run, test, result, frameworks);
  }
}

/**
 * Report a finished DEBUG run: nothing is cached, and a test no report covers
 * BY DESIGN is left without a verdict. An MTP module built with no reporter
 * writes no report when debugged ([TEST-MTP-DEBUG]), so its tests stay unmarked
 * instead of painted "No result reported"; a run that FAILED still reports that
 * on every test.
 * The debug flow has already logged the failure as a debug run's.
 */
export function reportDebugOutcome(
  run: vscode.TestRun,
  tests: readonly vscode.TestItem[],
  outcome: ReportableOutcome,
  mtp: MtpRunPlan | undefined,
): void {
  const unreported = (test: vscode.TestItem): boolean =>
    mtp !== undefined && ownedBy(mtp, test.id) && !outcome.results.has(test.id);
  const reportable =
    outcome.failure === undefined ? tests.filter((test) => !unreported(test)) : tests;
  appendRunOutput(run, outcome.output);
  reportResults(run, reportable, outcome, undefined);
}

/** A selected test the run never reported on: build failure or no match. */
function reportMissing(
  run: vscode.TestRun,
  test: vscode.TestItem,
  outcome: ReportableOutcome,
  cache: CacheWriter | undefined,
): void {
  const message = outcome.failure ?? `No result reported for ${test.id} (filter matched no test)`;
  cache?.(test.id, { outcome: 'notRun', passed: false, message });
  run.errored(test, new vscode.TestMessage(message));
}

/** Report the same hard failure against every selected test. */
export function reportAll(
  run: vscode.TestRun,
  tests: readonly vscode.TestItem[],
  message: string,
  cache: CacheWriter,
): void {
  for (const test of tests) {
    cache(test.id, { outcome: 'notRun', passed: false, message });
    run.errored(test, new vscode.TestMessage(message));
  }
}

/** Report one TRX result onto the VS Code test run. */
export function reportResult(
  run: vscode.TestRun,
  test: vscode.TestItem,
  result: TrxTestResult,
  frameworks?: FrameworkIndex,
): void {
  // What the test wrote, attached to THAT test in Test Results ([TEST-RUN-OUTPUT]).
  if (result.output !== undefined) run.appendOutput(terminalText(result.output), undefined, test);
  if (result.outcome === 'passed') {
    run.passed(test, result.durationMs);
    return;
  }
  if (result.outcome === 'skipped') {
    run.skipped(test);
    return;
  }
  run.failed(test, failureMessages(result, frameworks), result.durationMs);
}

/**
 * The failure pane's messages: one per FAILING framework, `[net48] …`, when the
 * rows came from several frameworks ([NETFX-TEST-RESULTS]); else the one text.
 */
function failureMessages(result: TrxTestResult, frameworks?: FrameworkIndex): vscode.TestMessage[] {
  const failing = frameworks === undefined ? undefined : perFrameworkFailures(result, frameworks);
  if (failing !== undefined && failing.length > 0) {
    return failing.map((each) => new vscode.TestMessage(`[${each.framework}] ${each.text}`));
  }
  const detail = [result.message, result.stackTrace]
    .filter((part) => part !== undefined)
    .join('\n');
  return [new vscode.TestMessage(detail === '' ? 'Test failed' : detail)];
}

/**
 * An EMPTY `.sharplsp-coverage` next to the solution. `findCoberturaFile` takes
 * the first report one level down, so a directory left over from an earlier run
 * makes the Testing view show yesterday's coverage for today's run. It is the
 * run's results directory in the user's repo, so a link in it, or the directory
 * itself being one, loses the link and never what it names.
 */
export function freshCoverageDir(cwd: string): string {
  const dir = joinPath(cwd, COVERAGE_DIR);
  const removed = removeDirRecursive(dir);
  if (!removed.ok) throw new Error(removed.error);
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

/**
 * Attach any Cobertura report the coverage run produced to the test run.
 *
 * The reports are MERGED per file rather than attached one by one. Two test
 * projects covering one library each report that library, and the per-line
 * detail behind an entry is stashed by file URI — so attaching both entries
 * left the last report parsed answering for both, and a function the other
 * project executed came back uncovered ([TEST-COVERAGE]).
 */
export function addCoverage(app: App, run: vscode.TestRun, resultsDirectory: string): void {
  const reports = findCoberturaFiles(resultsDirectory);
  const files = mergeCoberturaReports(app, reports);
  for (const fileCoverage of files) {
    run.addCoverage(fileCoverage);
  }
  info(
    app,
    `Coverage loaded: ${String(files.length)} files from ${String(reports.length)} report(s)`,
  );
}
