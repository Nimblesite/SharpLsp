/**
 * Centralized reactive Signals store for the Test Explorer.
 *
 * Owns the active test tree snapshot (and derived runner/framework plans),
 * discovery lifecycle state, cached test results, status CodeLens enablement,
 * per-file coverage details, and failed `noBuild` discovery backoff state.
 *
 * Implements [VSCODE-REACTIVITY-STATE], [TEST-REACTIVITY-BUILD],
 * [TEST-STATUS-LENS], and [TEST-COVERAGE].
 */

import * as fs from 'node:fs';
import type * as vscode from 'vscode';
import { State } from 'vscode-languageclient/node';
import { info } from './log.js';
import { hasExtension, joinPath, normalizePath, sameFileName } from './paths.js';
import { testConfiguration } from './test-configuration.js';
import { FrameworkIndex } from './test-frameworks.js';
import type { TestListing } from './test-listing-model.js';
import { dirOf } from './test-mtp-modules.js';
import { VSTEST_ONLY, type RunnerMap } from './test-run-routes.js';
import type { App } from './app.js';

/** What one discovery sweep collected across every target. */
export interface Sweep {
  readonly items: vscode.TestItem[];
  readonly errors: vscode.TestItem[];
  readonly listings: TestListing[];
}

/** One atomic visible tree together with its matching runner and framework plans. */
export interface TestTreeSnapshot {
  readonly sweep: Sweep;
  readonly targetCount: number;
  readonly runners: RunnerMap;
  readonly frameworks: FrameworkIndex;
}

/** Backoff record for a discovery target whose last `noBuild` sweep failed. */
export interface FailedDiscoveryState {
  readonly outputStamp: string;
  readonly consecutiveFailures: number;
  readonly nextRetryAtMs: number;
}

interface StampAccumulator {
  count: number;
  totalSize: number;
  maxMtimeMs: number;
}

const BACKOFF_BASE_MS = 5_000;
const BACKOFF_FACTOR = 3;
const BACKOFF_MAX_MS = 60_000;
const MAX_ROOT_DEPTH = 4;
const MAX_BIN_DEPTH = 3;
const SKIP_SCAN_DIRS: ReadonlySet<string> = new Set([
  '.git',
  '.sharplsp-coverage',
  '.vs',
  '.vscode',
  '.vscode-test',
  'dist',
  'node_modules',
  'obj',
  'out',
  'packages',
  'target',
]);

/** Current runner plan derived from the centralized tree Signal. */
export function currentRunners(app: App): RunnerMap {
  return app.testTree.peek()?.runners ?? VSTEST_ONLY;
}

/** Current multi-target framework index derived from the centralized tree Signal. */
export function currentFrameworks(app: App): FrameworkIndex {
  return app.testTree.peek()?.frameworks ?? new FrameworkIndex();
}

/** Store per-line coverage details for one source URI in the centralized Signal. */
export function setCoverageDetails(
  app: App,
  uriKey: string,
  details: readonly vscode.StatementCoverage[],
): void {
  const next = new Map(app.testCoverageDetails.peek());
  next.set(uriKey, [...details]);
  app.testCoverageDetails.value = next;
}

/** Read per-line coverage details for one source URI from the centralized Signal. */
export function coverageDetailsFor(app: App, uriKey: string): vscode.StatementCoverage[] {
  return [...(app.testCoverageDetails.peek().get(uriKey) ?? [])];
}

/**
 * Fingerprint of compiled outputs under `bin/<configuration>` beneath `target`.
 * Used to skip repeated failing `noBuild` sweeps when no output changed (#697).
 */
export function outputStampForTarget(target: string, configuration: string): string {
  const acc: StampAccumulator = { count: 0, totalSize: 0, maxMtimeMs: 0 };
  scanForBinDirs(dirOf(target), configuration, 0, acc);
  return `${configuration.toLowerCase()}:${String(acc.count)}:${String(acc.totalSize)}:${String(acc.maxMtimeMs)}`;
}

/** True when a previously failing `noBuild` target should be skipped now (#697). */
export function shouldSkipFailedNoBuild(
  app: App,
  target: string,
  stamp: string,
  nowMs: number,
): boolean {
  const entry = app.failedBuildDiscovery.peek().get(normalizePath(target));
  if (entry === undefined) return false;
  return entry.outputStamp === stamp || nowMs < entry.nextRetryAtMs;
}

/** Update failure backoff state after a `noBuild` discovery attempt (#697). */
export function recordNoBuildOutcome(
  app: App,
  target: string,
  succeeded: boolean,
  stamp: string,
  nowMs: number,
): void {
  const key = normalizePath(target);
  const current = app.failedBuildDiscovery.peek();
  if (succeeded) {
    if (!current.has(key)) return;
    const next = new Map(current);
    next.delete(key);
    app.failedBuildDiscovery.value = next;
    return;
  }
  const consecutiveFailures = (current.get(key)?.consecutiveFailures ?? 0) + 1;
  const delayMs = backoffDelayMs(consecutiveFailures);
  const next = new Map(current);
  next.set(key, {
    outputStamp: stamp,
    consecutiveFailures,
    nextRetryAtMs: delayMs === 0 ? 0 : nowMs + delayMs,
  });
  app.failedBuildDiscovery.value = next;
}

/** Clear stored `noBuild` failure backoff for `targets` (or all targets when omitted). */
export function clearFailedBuildDiscovery(app: App, targets?: readonly string[]): void {
  const current = app.failedBuildDiscovery.peek();
  if (current.size === 0) return;
  if (targets === undefined) {
    app.failedBuildDiscovery.value = new Map();
    return;
  }
  const next = new Map(current);
  let removed = false;
  for (const target of targets) {
    if (next.delete(normalizePath(target))) removed = true;
  }
  if (removed) app.failedBuildDiscovery.value = next;
}

/**
 * Run a `noBuild` listing for `target` unless its failed output stamp is unchanged
 * or still inside its exponential backoff window (#697).
 */
export async function listNoBuildWithBackoff(
  app: App,
  target: string,
  list: () => Promise<TestListing>,
): Promise<TestListing | undefined> {
  const config = await safeTestConfiguration(app, target);
  const stamp = outputStampForTarget(target, config);
  if (shouldSkipFailedNoBuild(app, target, stamp, Date.now())) {
    info(app, `Test discovery (${target}): skipping repeated failing noBuild sweep`);
    return undefined;
  }
  const listing = await list();
  const succeeded = listing.ok || listing.names.length > 0;
  const afterStamp = succeeded ? stamp : outputStampForTarget(target, config);
  recordNoBuildOutcome(app, target, succeeded, afterStamp, Date.now());
  return listing;
}

async function safeTestConfiguration(app: App, target: string): Promise<string> {
  if (app.client.value?.state !== State.Running) return 'Debug';
  try {
    return await testConfiguration(app, target);
  } catch {
    return 'Debug';
  }
}

/** First failure relies on stamp matching; 2nd+ consecutive failure applies exponential backoff. */
function backoffDelayMs(consecutiveFailures: number): number {
  if (consecutiveFailures <= 1) return 0;
  return Math.min(BACKOFF_MAX_MS, BACKOFF_BASE_MS * BACKOFF_FACTOR ** (consecutiveFailures - 2));
}

function scanForBinDirs(
  dir: string,
  configuration: string,
  depth: number,
  acc: StampAccumulator,
): void {
  if (depth > MAX_ROOT_DEPTH) return;
  for (const entry of readDirSafe(dir)) {
    if (!entry.isDirectory()) continue;
    if (sameFileName(entry.name, 'bin')) {
      scanBinConfig(joinPath(dir, entry.name), configuration, acc);
      continue;
    }
    if (!SKIP_SCAN_DIRS.has(entry.name.toLowerCase())) {
      scanForBinDirs(joinPath(dir, entry.name), configuration, depth + 1, acc);
    }
  }
}

function scanBinConfig(binDir: string, configuration: string, acc: StampAccumulator): void {
  for (const entry of readDirSafe(binDir)) {
    if (entry.isDirectory() && sameFileName(entry.name, configuration)) {
      accumulateAssemblies(joinPath(binDir, entry.name), 0, acc);
    }
  }
}

function accumulateAssemblies(dir: string, depth: number, acc: StampAccumulator): void {
  if (depth > MAX_BIN_DEPTH) return;
  for (const entry of readDirSafe(dir)) {
    const full = joinPath(dir, entry.name);
    if (entry.isDirectory()) {
      accumulateAssemblies(full, depth + 1, acc);
      continue;
    }
    if (entry.isFile() && hasExtension(entry.name, '.dll', '.exe')) {
      recordAssemblyStat(full, acc);
    }
  }
}

function recordAssemblyStat(file: string, acc: StampAccumulator): void {
  try {
    const stat = fs.statSync(file);
    acc.count += 1;
    acc.totalSize += stat.size;
    acc.maxMtimeMs = Math.max(acc.maxMtimeMs, Math.trunc(stat.mtimeMs));
  } catch {
    // Disappearing build output during scan is ignored.
  }
}

function readDirSafe(dir: string): fs.Dirent[] {
  try {
    return fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
}
