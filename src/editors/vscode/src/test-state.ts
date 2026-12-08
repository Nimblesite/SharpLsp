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
import { Signal } from './signals.js';
import * as state from './state.js';
import { testConfiguration } from './test-configuration.js';
import { FrameworkIndex } from './test-frameworks.js';
import type { TestListing } from './test-listing-model.js';
import { dirOf } from './test-mtp-modules.js';
import type { CachedTestResult } from './test-reporting.js';
import { VSTEST_ONLY, type RunnerMap } from './test-run-routes.js';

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
const EMPTY_FRAMEWORKS = new FrameworkIndex();
const SKIP_SCAN_DIRS = new Set([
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

/** Centralized Test Explorer Signals ([VSCODE-REACTIVITY-STATE]). */
export const testTree = new Signal<TestTreeSnapshot | undefined>(undefined);
export const testDiscoveryActive = new Signal<boolean>(false);
export const testDiscoveryGeneration = new Signal<number>(0);
export const testResults = new Signal<ReadonlyMap<string, CachedTestResult>>(new Map());
export const testLensEnabled = new Signal<boolean>(true);
export const testCoverageDetails = new Signal<
  ReadonlyMap<string, readonly vscode.StatementCoverage[]>
>(new Map());
export const failedBuildDiscovery = new Signal<ReadonlyMap<string, FailedDiscoveryState>>(
  new Map(),
);

/** Current runner plan derived from the centralized tree Signal. */
export function currentRunners(): RunnerMap {
  return testTree.peek()?.runners ?? VSTEST_ONLY;
}

/** Current multi-target framework index derived from the centralized tree Signal. */
export function currentFrameworks(): FrameworkIndex {
  return testTree.peek()?.frameworks ?? EMPTY_FRAMEWORKS;
}

/** Store per-line coverage details for one source URI in the centralized Signal. */
export function setCoverageDetails(
  uriKey: string,
  details: readonly vscode.StatementCoverage[],
): void {
  const next = new Map(testCoverageDetails.peek());
  next.set(uriKey, [...details]);
  testCoverageDetails.value = next;
}

/** Read per-line coverage details for one source URI from the centralized Signal. */
export function coverageDetailsFor(uriKey: string): vscode.StatementCoverage[] {
  return [...(testCoverageDetails.peek().get(uriKey) ?? [])];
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
export function shouldSkipFailedNoBuild(target: string, stamp: string, nowMs: number): boolean {
  const entry = failedBuildDiscovery.peek().get(normalizePath(target));
  if (entry === undefined) return false;
  return entry.outputStamp === stamp || nowMs < entry.nextRetryAtMs;
}

/** Update failure backoff state after a `noBuild` discovery attempt (#697). */
export function recordNoBuildOutcome(
  target: string,
  succeeded: boolean,
  stamp: string,
  nowMs: number,
): void {
  const key = normalizePath(target);
  const current = failedBuildDiscovery.peek();
  if (succeeded) {
    if (!current.has(key)) return;
    const next = new Map(current);
    next.delete(key);
    failedBuildDiscovery.value = next;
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
  failedBuildDiscovery.value = next;
}

/** Clear stored `noBuild` failure backoff for `targets` (or all targets when omitted). */
export function clearFailedBuildDiscovery(targets?: readonly string[]): void {
  const current = failedBuildDiscovery.peek();
  if (current.size === 0) return;
  if (targets === undefined) {
    failedBuildDiscovery.value = new Map();
    return;
  }
  const next = new Map(current);
  let removed = false;
  for (const target of targets) {
    if (next.delete(normalizePath(target))) removed = true;
  }
  if (removed) failedBuildDiscovery.value = next;
}

/**
 * Run a `noBuild` listing for `target` unless its failed output stamp is unchanged
 * or still inside its exponential backoff window (#697).
 */
export async function listNoBuildWithBackoff(
  target: string,
  list: () => Promise<TestListing>,
): Promise<TestListing | undefined> {
  const config = await safeTestConfiguration(target);
  const stamp = outputStampForTarget(target, config);
  if (shouldSkipFailedNoBuild(target, stamp, Date.now())) {
    info(`Test discovery (${target}): skipping repeated failing noBuild sweep`);
    return undefined;
  }
  const listing = await list();
  const succeeded = listing.ok || listing.names.length > 0;
  const afterStamp = succeeded ? stamp : outputStampForTarget(target, config);
  recordNoBuildOutcome(target, succeeded, afterStamp, Date.now());
  return listing;
}

async function safeTestConfiguration(target: string): Promise<string> {
  if (state.client.value?.state !== State.Running) return 'Debug';
  try {
    return await testConfiguration(target);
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
