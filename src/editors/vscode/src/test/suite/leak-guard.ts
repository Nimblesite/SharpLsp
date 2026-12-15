/**
 * Proof, at the end of EVERY suite, that nothing leaked while it ran: no server, sidecar or
 * debug adapter outlives its use, the extension's root holds nothing for work that ended,
 * and the extension host's heap gives back what the suite used.
 * Implements [DIST-CI-VSIX-LEAKS].
 */
import * as assert from 'node:assert/strict';
import * as v8 from 'node:v8';
import * as vm from 'node:vm';
import * as vscode from 'vscode';
import type { App } from '../../app.js';
import { liveApp } from './app-kit.js';
import {
  type ProcessSample,
  assertProcessResourceBound,
  isDebugAdapter,
  sampleOwnedProcesses,
  sidecarLanguage,
} from './real-repo-process-helpers';
import { DOTNET_CLI_MS, PROCESS_START_MS } from './test-timeouts';

const MIB = 1024 ** 2;

/** What one suite may add to the collected heap: its closures and Mocha's record of it. */
const SUITE_HEAP_GROWTH_MAX_BYTES = 64 * MIB;

/** What a whole chunk may add after its first suite, however many suites follow. */
const RUN_HEAP_GROWTH_MAX_BYTES = 160 * MIB;

const POLL_MS = 250;

/** Collect everything unreachable and answer what the extension host still holds. */
export function collectedHeapBytes(): number {
  v8.setFlagsFromString('--expose-gc');
  const collect = vm.runInNewContext('gc') as () => void;
  // The first pass runs finalizers; the second frees what only they kept.
  collect();
  collect();
  return process.memoryUsage().heapUsed;
}

/** Everything the root holds for work in flight, by name. Idle means none. */
export function inFlight(app: App): Record<string, number> {
  return {
    'debug session routers': app.debugRouters.peek().size,
    'Blazor launches': app.blazorLaunches.peek().running.size,
    'Blazor host processes': app.blazorLaunches.peek().processes.size,
    'project symbol requests': app.projectRequests.peek().size,
  };
}

/** Why the fleet is not one server's: a process that should have ended, or a second of its kind. */
export function fleetLeaks(samples: readonly ProcessSample[]): string[] {
  const name = (sample: ProcessSample): string => `${sample.name} (pid ${sample.pid.toString()})`;
  const kinds = new Map<string, ProcessSample[]>();
  for (const sample of samples) {
    const kind = isDebugAdapter(sample) ? 'debug adapter' : (sidecarLanguage(sample) ?? 'host');
    kinds.set(kind, [...(kinds.get(kind) ?? []), sample]);
  }
  return [...kinds].flatMap(([kind, members]) => {
    const allowed = kind === 'debug adapter' ? 0 : 1;
    return members.length > allowed
      ? [`${members.length.toString()} ${kind} processes: ${members.map(name).join(', ')}`]
      : [];
  });
}

/** Every leak visible now, in words. */
async function leaksNow(app: App): Promise<string[]> {
  const held = Object.entries(inFlight(app))
    .filter(([, count]) => count > 0)
    .map(([what, count]) => `${count.toString()} ${what} held`);
  const session = vscode.debug.activeDebugSession;
  return [
    ...held,
    ...(session === undefined ? [] : [`debug session "${session.name}" still runs`]),
    ...fleetLeaks(await sampleOwnedProcesses()),
  ];
}

/** Give ended work the time a process takes to come or go, then fail with whatever never did. */
async function assertNothingLeft(app: App, title: string): Promise<void> {
  // The wind-down clock starts at the first answer: reading the process table is not winding down.
  let leaks = await leaksNow(app);
  const deadline = Date.now() + PROCESS_START_MS;
  while (leaks.length > 0 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, POLL_MS));
    leaks = await leaksNow(app);
  }
  assert.deepStrictEqual(leaks, [], `"${title}" left work running`);
}

function assertGrowth(grown: number, limit: number, what: string): void {
  assert.ok(
    grown <= limit,
    `${what} kept ${Math.round(grown / MIB).toString()} MiB of heap after collection; ` +
      `the limit is ${(limit / MIB).toString()} MiB`,
  );
}

/** Guard every top-level suite of `root`, whatever file declared it. */
export function guardEverySuite(root: Mocha.Suite): void {
  const run: { first: number | undefined } = { first: undefined };
  for (const suite of root.suites) {
    let before = 0;
    suite.beforeAll('measure the heap', () => {
      before = collectedHeapBytes();
      run.first ??= before;
    });
    suite.afterAll('leaks nothing', async function () {
      // One cold process query, the wind-down poll, then two warm queries.
      this.timeout(DOTNET_CLI_MS);
      const app = await liveApp();
      await assertNothingLeft(app, suite.title);
      const samples = await sampleOwnedProcesses();
      for (const sample of samples) assertProcessResourceBound(sample);
      const after = collectedHeapBytes();
      assertGrowth(after - before, SUITE_HEAP_GROWTH_MAX_BYTES, `"${suite.title}"`);
      assertGrowth(after - (run.first ?? before), RUN_HEAP_GROWTH_MAX_BYTES, 'the whole run');
      if (process.env['SHARPLSP_LEAK_TRACE'] !== undefined)
        process.stdout.write(
          `LEAK ${suite.title} | heap ${(after / MIB).toFixed(1)} (+${((after - before) / MIB).toFixed(1)}) | fleet ${samples.map((s) => `${s.name}:${Math.round(s.rssBytes / MIB).toString()}`).join(' ')}\n`,
        );
    });
  }
}
