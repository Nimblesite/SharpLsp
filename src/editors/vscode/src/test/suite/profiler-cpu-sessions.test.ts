// Tests for [PROFILER-SHARED-LIBRARY-VSCODE]. See docs/specs/PROFILER-SPEC.md#PROFILER-SHARED-LIBRARY-VSCODE
//
// CPU sessions against live .NET targets: what `cpu.list` reports while a
// session runs, a snapshot that reports without ending the session, the named
// presets and their explicit overrides, the refusals (a second session on one
// PID, an unknown preset, an out-of-range rate), two sessions on two targets at
// once, a duration that ends a session by itself, a target that dies
// mid-session, and the live chrome (status bar, panel message, badge, the
// flaming row) the library paints from the server's progress. Ported from
// Basilisk's profiler-cpu-e2e, profiler-ux and process-reactive-store suites.
import * as assert from 'node:assert/strict';
import * as vscode from 'vscode';
import {
  flamegraphPanelState,
  lastProfileResult,
  profilerStatusText,
  processesViewState,
} from '@nimblesite/lsp-profiler-ui';
import type {
  ProfileReport,
  ProfileSessionList,
  StartProfileResult,
} from '@nimblesite/lsp-profiler-ui/out/src/wire-generated';
import {
  execute,
  executeError,
  profileFromRow,
  profilerStore,
  profilingSuite,
  rowOf,
  stopProfiling,
  Target,
  uiCommand,
  untilSampling,
  waitFor,
} from './profiler-kit';
import { twoTargetsSuite } from './profiler-flow-kit';
import { pollUntilResult } from './test-helpers';
import { LSP_RESPONSE_MS, PROCESS_START_MS } from './test-timeouts';

const SAMPLE_WINDOW_MS = 2_000;
const HOT_FUNCTIONS = [
  'SlowJsonParsing',
  'DeepCallStack',
  'StringBuilderAllocation',
  'LockContention',
];
const STOP_MS = 60_000;

async function start(
  pid: number,
  extra: Record<string, unknown> = {},
): Promise<StartProfileResult> {
  return execute<StartProfileResult>('cpu.start', { pid, ...extra });
}

async function stop(sessionId: string): Promise<ProfileReport> {
  return execute<ProfileReport>('cpu.stop', { session_id: sessionId });
}

async function sessions(): Promise<ProfileSessionList['sessions']> {
  return (await execute<ProfileSessionList>('cpu.list', {})).sessions;
}

/** The CPU capabilities the server advertised for the .NET runtime. */
function dotnetCpu(): { live_progress: boolean } | undefined {
  return profilerStore().capabilities.value?.runtimes.find((r) => r.id === 'dotnet')?.cpu;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** One entry of a `cpu.list` reply. */
type SessionEntry = ProfileSessionList['sessions'][number];

/** Assert a listed session carries the target's PID on the dotnet runtime. */
function assertListed(entry: SessionEntry | undefined, pid: number): asserts entry {
  assert.ok(entry, 'the session is listed');
  assert.equal(entry.pid, pid);
  assert.equal(entry.runtime, 'dotnet');
}

/** Assert `report` carries samples; `why` prefixes the count in the failure. */
function assertHasSamples(report: ProfileReport, why: string): void {
  assert.ok(report.total_samples > 0, `${why}: ${report.total_samples}`);
}

/** Assert `sessionId` left the live session list. */
async function assertSessionGone(sessionId: string, why: string): Promise<void> {
  assert.deepEqual(
    (await sessions()).filter((s) => s.session_id === sessionId),
    [],
    why,
  );
}

suite('CPU sessions — list, snapshot and presets over the wire', () => {
  const live = profilingSuite('profiler-cpu-sessions-', 'ProfileTarget');
  // A test that fails mid-way must not leave its session running into the next
  // one: every test starts from an empty session list.
  teardown(async function () {
    this.timeout(STOP_MS);
    for (const session of await sessions()) {
      await stop(session.session_id);
    }
  });

  test('a running session is listed with its PID, runtime, version, start time and growing counts', async function () {
    this.timeout(STOP_MS);
    const { target } = live;
    const started = await start(target.pid);
    assert.equal(started.pid, target.pid);
    assert.ok(started.runtime_version.length > 0, 'the backend reports the runtime version');
    const listed = (await sessions()).find((s) => s.session_id === started.session_id);
    assertListed(listed, target.pid);
    assert.equal(listed.runtime_version, started.runtime_version);
    assert.ok(!Number.isNaN(Date.parse(listed.started_at)), `RFC 3339 start: ${listed.started_at}`);
    const later = await pollUntilResult(
      async () => (await sessions()).find((s) => s.session_id === started.session_id),
      (entry) => entry !== undefined && entry.duration_secs >= 1 && entry.sample_count > 0,
      PROCESS_START_MS,
      SAMPLE_WINDOW_MS / 4,
      'live duration and sample count to grow',
    );
    assert.ok(later, 'still listed');
    assert.ok(later.duration_secs >= 1, `duration advances: ${later.duration_secs}`);
    // The .NET backend records in segments and streams each finished one
    // (lsp-profiler's PROF-DOTNET-CPU), so its live count is real and grows,
    // a segment behind; the report carries the final one.
    assert.equal(dotnetCpu()?.live_progress, true, 'the capability the count follows');
    assert.ok(later.sample_count > 0, `the live count grows mid-session: ${later.sample_count}`);
    const report = await stop(started.session_id);
    assertHasSamples(report, 'the stop report carries the samples');
    await assertSessionGone(started.session_id, 'a stopped session leaves the list');
  });

  test('a snapshot reports the data so far and the session keeps running', async function () {
    this.timeout(STOP_MS);
    const { target } = live;
    const started = await start(target.pid);
    const snap = await pollUntilResult(
      () => execute<ProfileReport>('cpu.snapshot', { session_id: started.session_id }),
      (report) => report.total_samples > 0,
      PROCESS_START_MS,
      SAMPLE_WINDOW_MS / 4,
      'a snapshot with samples',
    );
    assert.equal(snap.session_id, started.session_id);
    assertHasSamples(snap, 'snapshot has samples');
    assert.ok(snap.hot_functions.length > 0, 'snapshot has hot functions');
    assert.ok(
      (await sessions()).some((s) => s.session_id === started.session_id),
      'the session is still listed after a snapshot',
    );
    await pollUntilResult(
      () => execute<ProfileReport>('cpu.snapshot', { session_id: started.session_id }),
      (next) => next.total_samples > snap.total_samples,
      PROCESS_START_MS,
      SAMPLE_WINDOW_MS / 4,
      'the session to keep collecting samples past the first snapshot',
    );
    const report = await stop(started.session_id);
    assert.ok(
      report.total_samples > snap.total_samples,
      `the final report keeps sampling past the snapshot: ${report.total_samples} > ${snap.total_samples}`,
    );
  });

  test('a second session on the same PID is ALREADY_PROFILING; the first is untouched', async function () {
    this.timeout(STOP_MS);
    const { target } = live;
    const started = await start(target.pid);
    const error = await executeError('cpu.start', { pid: target.pid });
    assert.equal(error?.code, -32004, error?.message ?? 'no error');
    assert.ok(
      (await sessions()).some((s) => s.session_id === started.session_id),
      'the original session survives the refused start',
    );
    await stop(started.session_id);
  });

  for (const [preset, rate] of [
    ['quick', 100],
    ['detailed', 200],
    ['longRunning', 50],
    ['default', 100],
  ] as const) {
    test(`preset ${preset} samples at ${rate} Hz`, async function () {
      this.timeout(STOP_MS);
      const { target } = live;
      const started = await start(target.pid, { preset });
      await sleep(SAMPLE_WINDOW_MS / 2);
      const report = await stop(started.session_id);
      assert.equal(report.sample_rate, rate);
    });
  }

  test('an explicit sample rate overrides the preset', async function () {
    this.timeout(STOP_MS);
    const { target } = live;
    const started = await start(target.pid, { preset: 'detailed', sample_rate: 77 });
    await sleep(SAMPLE_WINDOW_MS / 2);
    assert.equal((await stop(started.session_id)).sample_rate, 77);
  });

  test('an unknown preset is INVALID_PARAMS and names the accepted ones', async function () {
    this.timeout(LSP_RESPONSE_MS);
    const { target } = live;
    const error = await executeError('cpu.start', { pid: target.pid, preset: 'turbo' });
    assert.equal(error?.code, -32602, error?.message ?? 'no error');
    for (const name of ['quick', 'detailed', 'longRunning']) {
      assert.ok(error.message.includes(name), `the error lists ${name}: ${error.message}`);
    }
  });

  test('a sample rate outside 1..10000 Hz is INVALID_PARAMS', async function () {
    this.timeout(LSP_RESPONSE_MS);
    const { target } = live;
    for (const rate of [0, 10_001]) {
      const error = await executeError('cpu.start', { pid: target.pid, sample_rate: rate });
      assert.equal(error?.code, -32602, `${rate} Hz: ${error?.message ?? 'no error'}`);
    }
    assert.deepEqual(await sessions(), [], 'a refused start leaves no session behind');
  });

  test('a duration ends the session by itself and its report is kept for stop', async function () {
    this.timeout(STOP_MS);
    const { target } = live;
    const started = await start(target.pid, { duration_secs: 1 });
    await pollUntilResult(
      () => sessions(),
      (list) => !list.some((s) => s.session_id === started.session_id),
      PROCESS_START_MS,
      SAMPLE_WINDOW_MS / 4,
      'the timed session to end by itself',
    );
    const report = await stop(started.session_id);
    assert.equal(report.session_id, started.session_id);
    assert.ok(report.total_samples > 0, 'the kept report has the samples it took');
    assert.ok(
      report.duration_secs < 3,
      `the session ended near its limit: ${report.duration_secs}s`,
    );
  });
});

suite('CPU sessions — concurrency and a target that dies', () => {
  const live = twoTargetsSuite('profiler-cpu-conc-');

  test('two targets profile at once and stopping one leaves the other running', async function () {
    this.timeout(STOP_MS * 2);
    const { first, second } = live;
    const a = await start(first.pid);
    const b = await start(second.pid);
    assert.notEqual(a.session_id, b.session_id);
    const both = await sessions();
    assert.deepEqual(
      both.map((s) => s.pid).sort((x, y) => x - y),
      [first.pid, second.pid].sort((x, y) => x - y),
    );
    await untilSampling(a.session_id);
    await untilSampling(b.session_id);
    await sleep(SAMPLE_WINDOW_MS);
    const reportA = await stop(a.session_id);
    assert.equal(reportA.pid, first.pid);
    assert.deepEqual(
      (await sessions()).map((s) => s.session_id),
      [b.session_id],
    );
    const reportB = await stop(b.session_id);
    assert.equal(reportB.pid, second.pid);
    assert.ok(
      reportB.hot_functions.some((fn) => fn.name.includes('Spin')),
      `each report is its own target's: ${reportB.hot_functions.map((f) => f.name).join(', ')}`,
    );
  });

  test('a target killed mid-session still yields the samples taken before it died', async function () {
    this.timeout(STOP_MS + PROCESS_START_MS);
    const victim = await Target.start('ProfileTarget');
    const started = await start(victim.pid);
    await untilSampling(started.session_id);
    await sleep(SAMPLE_WINDOW_MS);
    victim.stop();
    await sleep(1_000);
    const report = await stop(started.session_id);
    assert.equal(report.pid, victim.pid);
    assertHasSamples(report, 'samples before death are kept');
    await assertSessionGone(started.session_id, 'the dead session is gone from the list');
  });
});

suite('CPU sessions — live chrome through the UI', () => {
  const live = profilingSuite('profiler-cpu-ui-', 'ProfileTarget', {
    started: () => vscode.commands.executeCommand(uiCommand('refreshProcesses')),
    stopping: async () => {
      if (profilerStore().profiler.value.cpu === 'active') {
        await vscode.commands.executeCommand(uiCommand('profileStop'));
      }
    },
  });

  test('Stop and Snapshot with no session change nothing', async function () {
    this.timeout(LSP_RESPONSE_MS);
    const before = lastProfileResult();
    await vscode.commands.executeCommand(uiCommand('profileStop'));
    await vscode.commands.executeCommand(uiCommand('profileSnapshot'));
    assert.equal(profilerStore().profiler.value.cpu, 'idle');
    assert.equal(lastProfileResult(), before, 'no result is invented');
  });

  test('while profiling: elapsed time and the live sample count tick, the panel and badge follow, and the row flames', async function () {
    this.timeout(STOP_MS);
    const { target } = live;
    const store = profilerStore();
    await profileFromRow(target.pid);
    await waitFor(
      () => store.profiler.value.durationSecs,
      (secs) => secs >= 1,
      LSP_RESPONSE_MS,
      'progress ticks',
    );
    assert.equal(dotnetCpu()?.live_progress, true);
    await waitFor(
      () => store.profiler.value.sampleCount,
      (count) => count > 0,
      LSP_RESPONSE_MS,
      'a live sample count from the first finished segment',
    );
    await waitFor(
      () => profilerStatusText() ?? '',
      (text) => /[1-9][\d.]* ?K? samples/.test(text),
      LSP_RESPONSE_MS,
      'the status bar to show the live sample count',
    );
    const chrome = processesViewState();
    assert.ok(
      chrome.message?.startsWith(`🔥 Profiling PID ${target.pid}`) === true,
      `the panel shows the live profile: ${String(chrome.message)}`,
    );
    assert.equal(chrome.badge, 1);
    const row = await waitFor(
      () => rowOf(target?.pid ?? 0),
      (item) => item?.contextValue === 'processProfiling',
      LSP_RESPONSE_MS,
      'flaming row',
    );
    assert.ok(
      row?.iconPath instanceof vscode.ThemeIcon && row.iconPath.id === 'flame',
      'the row flames',
    );
  });

  test('a second Profile CPU while one runs is refused and starts nothing', async function () {
    this.timeout(LSP_RESPONSE_MS);
    const { target } = live;
    const store = profilerStore();
    const running = store.profiler.value.cpuSessionId;
    await vscode.commands.executeCommand(uiCommand('profileProcess'), {
      process: { pid: target.pid, debuggable: true, runtime: 'dotnet' },
    });
    assert.equal(store.profiler.value.cpuSessionId, running, 'the running session is kept');
    assert.equal((await sessions()).length, 1, 'no second server session');
  });

  test('a UI snapshot lands this session’s result and keeps profiling', async function () {
    this.timeout(STOP_MS);
    const running = profilerStore().profiler.value.cpuSessionId;
    await vscode.commands.executeCommand(uiCommand('profileSnapshot'));
    const snap = await waitFor(
      () => lastProfileResult(),
      (result) => result?.sessionId === running,
      STOP_MS,
      'snapshot result',
    );
    assert.ok(snap);
    assert.equal(profilerStore().profiler.value.cpu, 'active', 'profiling continues');
  });

  test('stop lands the results panel under the SharpLsp brand with the hot functions', async function () {
    this.timeout(STOP_MS);
    await stopProfiling(STOP_MS);
    const panel = flamegraphPanelState();
    assert.ok(panel, 'the results panel is open');
    assert.equal(panel.title, 'SharpLsp Profiler');
    assert.ok(
      panel.html.includes('<span class="accent">SHARPLSP</span> PROFILER'),
      'brand heading',
    );
    assert.ok(!/basilisk/i.test(panel.html), 'no other product named');
    assert.ok(
      HOT_FUNCTIONS.some((name) => panel.html.includes(name)),
      "ProfileTarget's hot functions are in the panel data",
    );
    assert.deepEqual(
      processesViewState(),
      { message: undefined, badge: undefined },
      'chrome clears',
    );
    assert.equal(profilerStatusText(), undefined);
  });
});
