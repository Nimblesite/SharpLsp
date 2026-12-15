// Tests for [PROFILER-SHARED-LIBRARY-VSCODE] and [PROFILER-SHARED-LIBRARY-ENGINE-HEAP]:
// SharpLsp's own C# and F# sidecars are memory-profiled from the editor, through
// the same commands a user clicks, and every snapshot holds the whole heap.
// A snapshot that captured nothing left the dashboard and its graph empty.
import * as assert from 'node:assert/strict';
import * as vscode from 'vscode';
import { memoryDashboardState } from '@nimblesite/lsp-profiler-ui';
import type {
  MemoryStep,
  ProcessInfo,
  ProcessList,
} from '@nimblesite/lsp-profiler-ui/out/src/wire-generated';
import { executableName, joinPath, samePath } from '../../paths';
import {
  assertTrackingInStatusBar,
  completed,
  embedded,
  execute,
  executeError,
  profilerStore,
  retentionGraph,
  rowOf,
  stopTracking,
  trackMemory,
  uiCommand,
  waitFor,
} from './profiler-kit';
import { CODE } from './profiler-fsharp-soak-kit';
import {
  closeAllEditors,
  EXTENSION_ID,
  setupLspTestSuite,
  teardownLspTestSuite,
} from './test-helpers';
import { ACTIVATION_MS } from './test-timeouts';

/** What the dashboard embeds for its charts. */
interface Allocation {
  size: number;
  count: number;
  typeName: string;
}
interface TimelinePoint {
  timestamp: number;
  currentMemory: number;
  peakMemory: number;
  gcObjects: number;
}
interface GenerationSize {
  name: string;
  size: number;
}

const GENERATIONS = ['Gen 0', 'Gen 1', 'Gen 2', 'LOH', 'POH'];
/** A compiler that has loaded anything holds far more than this. */
const LEAST_OBJECTS = 10_000;
const STEP_MS = 120_000;

/** Each sidecar, and the namespaces only its own compiler puts on the heap. */
const SIDECARS = [
  { stem: 'sharplsp-sidecar-csharp', owns: ['Microsoft.CodeAnalysis.', 'Roslyn.'] },
  { stem: 'sharplsp-sidecar-fsharp', owns: ['FSharp.Compiler.', 'Microsoft.FSharp.'] },
] as const;

/** Where this extension's own copy of `stem` runs from. */
function bundled(stem: string): string {
  const extension = vscode.extensions.getExtension(EXTENSION_ID);
  assert.ok(extension, 'the extension is installed');
  return joinPath(extension.extensionPath, 'bin', 'all', executableName(stem));
}

/** This editor's own running `stem`, as the profiler lists it: never another window's. */
async function listed(stem: string): Promise<ProcessInfo[]> {
  const listing = await execute<ProcessList>('processes', { workspace_roots: [] });
  const path = bundled(stem);
  return listing.processes.filter(
    (process) => process.executable !== undefined && samePath(process.executable, path),
  );
}

/** `listed`, once the sidecar is up: the host starts each one with the workspace. */
async function running(stem: string): Promise<ProcessInfo[]> {
  const deadline = Date.now() + ACTIVATION_MS;
  let found = await listed(stem);
  while (found.length === 0 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 500));
    found = await listed(stem);
  }
  return found;
}

function assertAttachable(sidecar: ProcessInfo, stem: string): void {
  // Linux reports at most the first 15 bytes of a process name; Windows appends `.exe`.
  assert.ok(
    sidecar.name.length > 0 && (stem.startsWith(sidecar.name) || sidecar.name.startsWith(stem)),
    `listed under its own name: ${sidecar.name}`,
  );
  assert.equal(sidecar.runtime, 'dotnet', 'recognised as a .NET process');
  assert.equal(sidecar.attachable, true, 'its diagnostics endpoint is open');
  assert.equal(sidecar.requires_elevation, false, 'the same user owns it');
  assert.ok(sidecar.pid > 0, 'a real pid');
  assert.ok((sidecar.physical_memory_bytes ?? 0) > 0, 'its memory is measured');
  assert.ok(sidecar.resident_memory_bytes > 0, 'its resident set is measured');
  assert.match(sidecar.runtime_version ?? '', /^\d+\.\d+/u, 'its runtime version is known');
}

/** The points the dashboard's timeline plots, one a snapshot. */
function plotted(html: string): TimelinePoint[] {
  return (embedded(html, 'timeline') ?? []) as TimelinePoint[];
}

/**
 * The allocation chart: filled, largest first, the compiler's own types on it. Two rows may
 * share a name: the same type loaded by two assemblies is two runtime types.
 */
function assertAllocations(html: string, owns: readonly string[]): void {
  const allocations = (embedded(html, 'allocations') ?? []) as Allocation[];
  assert.ok(allocations.length >= 10, `the allocation chart has rows: ${allocations.length}`);
  for (const row of allocations) {
    assert.ok(row.typeName.length > 0, 'every row names its type');
    assert.ok(row.size > 0, `${row.typeName} has bytes`);
    assert.ok(row.count > 0, `${row.typeName} has instances`);
  }
  const names = allocations.map((row) => row.typeName);
  assert.ok(names.includes('System.String'), `strings are on every .NET heap: ${names.join()}`);
  assert.ok(
    names.some((name) => owns.some((prefix) => name.includes(prefix))),
    `the sidecar's own compiler types are charted: ${names.join()}`,
  );
  const sizes = allocations.map((row) => row.size);
  assert.deepEqual(
    sizes,
    [...sizes].sort((a, b) => b - a),
    'largest types first',
  );
}

/** The dashboard's charts after `points` snapshots: none may be empty. */
function assertDashboard(points: number, owns: readonly string[]): TimelinePoint[] {
  const state = memoryDashboardState();
  assert.ok(state, 'the snapshot opened the memory dashboard');
  assert.equal(state.title, 'SharpLsp Memory Dashboard', 'the dashboard is SharpLsp-branded');
  assertAllocations(state.html, owns);
  const generations = (embedded(state.html, 'generationSizes') ?? []) as GenerationSize[];
  assert.deepEqual(
    generations.map((generation) => generation.name),
    GENERATIONS,
    'every generation is charted',
  );
  assert.ok(
    generations.reduce((sum, generation) => sum + generation.size, 0) > 0,
    'the generations hold the heap',
  );
  const kept = embedded(state.html, 'heapProfileFile');
  assert.ok(typeof kept === 'string' && kept.length > 0, 'the snapshot is kept as a heap profile');
  const timeline = plotted(state.html);
  assert.equal(timeline.length, points, `one timeline point per snapshot: ${timeline.length}`);
  for (const point of timeline) {
    assert.ok(point.currentMemory > 0, 'live bytes are plotted');
    assert.ok(point.gcObjects > LEAST_OBJECTS, `live objects are plotted: ${point.gcObjects}`);
    assert.ok(point.peakMemory >= point.currentMemory, 'the peak is never below the live heap');
    assert.ok(point.timestamp > 0, 'each point is timed');
  }
  return timeline;
}

/** Snapshot through the command a user clicks, and wait for its timeline point. */
async function snapshotFromTheEditor(points: number): Promise<void> {
  await vscode.commands.executeCommand(uiCommand('memorySnapshot'));
  await waitFor(
    () => plotted(memoryDashboardState()?.html ?? '').length,
    (count) => count >= points,
    STEP_MS,
    `${points} snapshots on the dashboard timeline`,
  );
}

/** A wire snapshot of the session holds the whole heap, compiler types included. */
async function assertWireSnapshot(
  session: { memory_session_id: string },
  owns: readonly string[],
): Promise<void> {
  const taken = completed(await execute<MemoryStep>('memory.snapshot', session));
  assert.ok(taken.outcome.kind === 'Snapshot', `a snapshot answers: ${taken.outcome.kind}`);
  const { snapshot } = taken.outcome;
  assert.ok(snapshot.current_bytes > 0, 'live bytes are measured');
  assert.ok(snapshot.object_count > LEAST_OBJECTS, `the whole heap: ${snapshot.object_count}`);
  assert.ok(snapshot.peak_bytes >= snapshot.current_bytes, 'the peak holds the live heap');
  assert.ok(snapshot.sites.length >= 20, `the heap has many types: ${snapshot.sites.length}`);
  assert.ok(
    snapshot.sites.every((site) => site.count > 0 && site.size_bytes > 0),
    'every site has instances and bytes',
  );
  assert.ok(
    snapshot.sites.some((site) => owns.some((prefix) => (site.type_name ?? '').includes(prefix))),
    'the compiler types are sites',
  );
  assert.deepEqual(
    (snapshot.generation_sizes ?? []).map((generation) => generation.name),
    GENERATIONS,
    'every generation is sized',
  );
}

/** Objects, retention graph, diff and collection all answer from the kept snapshot. */
async function assertWireSteps(session: { memory_session_id: string }): Promise<void> {
  const strings = completed(
    await execute<MemoryStep>('memory.objectsByType', {
      ...session,
      type_name: 'System.String',
      limit: 5,
    }),
  );
  assert.ok(strings.outcome.kind === 'Objects', `objects answer: ${strings.outcome.kind}`);
  assert.equal(strings.outcome.objects.objects.length, 5, 'the limit is honoured');
  assert.ok(strings.outcome.objects.total_count > 1000, 'every live string is counted');
  assert.ok(
    strings.outcome.objects.objects.every(
      (entry) => entry.type_name === 'System.String' && entry.size_bytes > 0,
    ),
    'every sample is a string with bytes',
  );
  const graph = await retentionGraph(session, 'System.String', 4, 25);
  assert.ok(graph.nodes.length > 1 && graph.nodes.length <= 25, 'the graph is within its budget');
  assert.ok(graph.edges.length > 0, 'the retention graph has edges: it is never empty');
  assert.ok(
    graph.nodes.some((node) => node.is_root),
    'a root holds the strings',
  );
  const diff = completed(await execute<MemoryStep>('memory.diff', session));
  assert.ok(diff.outcome.kind === 'Diff', `a diff answers: ${diff.outcome.kind}`);
  assert.equal(
    diff.outcome.diff.net_growth,
    diff.outcome.diff.total_growth - diff.outcome.diff.total_freed,
    'net = grown - freed',
  );
  const collection = completed(await execute<MemoryStep>('memory.gcCollect', session));
  assert.ok(collection.outcome.kind === 'Gc', `a collection answers: ${collection.outcome.kind}`);
  assert.equal(collection.outcome.gc.collected, 1, 'one collection is observed');
}

/** A stopped session refuses every step, and the sidecar it profiled is untouched. */
async function assertStopped(
  session: { memory_session_id: string },
  stem: string,
  pid: number,
): Promise<void> {
  assert.equal(profilerStore().profiler.value.memory, 'idle', 'tracking stopped');
  for (const step of ['memory.snapshot', 'memory.diff', 'memory.gcCollect', 'memory.stop']) {
    const refused = await executeError(step, session);
    assert.ok(refused, `${step} on a stopped session fails`);
    assert.equal(refused.code, CODE.OTHER, `${step} is refused: ${refused.message}`);
  }
  const [alive, ...extra] = await listed(stem);
  assert.ok(alive, 'profiling never ends the sidecar');
  assert.equal(extra.length, 0, 'and never starts another');
  assert.equal(alive.pid, pid, 'the same process is still serving the editor');
  assert.equal(alive.attachable, true, 'and can be profiled again');
}

suite("Memory profiling of SharpLsp's own sidecars", () => {
  let tmpDir = '';
  suiteSetup(async function () {
    this.timeout(ACTIVATION_MS);
    ({ tmpDir } = await setupLspTestSuite('profiler-sidecar-'));
  });
  suiteTeardown(async () => {
    await closeAllEditors();
    teardownLspTestSuite(tmpDir);
  });

  for (const { stem, owns } of SIDECARS) {
    test(`${stem}: listed as attachable, tracked from its row, snapshotted twice with every chart filled, stepped over the wire, stopped, and still running`, async function () {
      this.timeout(STEP_MS * 5);
      // ── The sidecar is a profiling target like any other .NET process.
      const [sidecar, ...others] = await running(stem);
      assert.ok(sidecar, `${stem} is running and listed`);
      assert.equal(others.length, 0, 'this editor runs one of each sidecar');
      assertAttachable(sidecar, stem);
      await vscode.commands.executeCommand(uiCommand('refreshProcesses'));
      const row = rowOf(sidecar.pid);
      assert.ok(row, 'the processes panel has its row');
      const label = typeof row.label === 'string' ? row.label : (row.label?.label ?? '');
      assert.ok(label.includes(sidecar.name), `the row names it: ${label}`);
      assert.match(row.contextValue ?? '', /^process/u, 'the row offers the process actions');

      // ── Track Memory, then a snapshot: every chart of the dashboard is filled.
      await trackMemory(sidecar.pid);
      const tracking = profilerStore().profiler.value;
      assert.equal(tracking.memory, 'active', 'tracking is live');
      const session = { memory_session_id: tracking.memorySessionId ?? '' };
      assert.ok(session.memory_session_id.length > 0, 'the session has an id');
      assertTrackingInStatusBar();
      await snapshotFromTheEditor(1);
      const [first] = assertDashboard(1, owns);
      assert.ok(first, 'the first snapshot is plotted');

      // ── A second snapshot adds a point: the timeline is a history, not a redraw.
      await snapshotFromTheEditor(2);
      const [again, second] = assertDashboard(2, owns);
      assert.ok(again && second, 'both snapshots are plotted');
      assert.equal(again.timestamp, first.timestamp, 'the first point is kept');
      assert.ok(second.timestamp >= first.timestamp, 'points run forward in time');

      // ── The same session over the wire: snapshot, objects, graph, diff, collection.
      await assertWireSnapshot(session, owns);
      await assertWireSteps(session);

      // ── Stop: the session ends, its steps are refused, and the sidecar is untouched.
      await stopTracking();
      await assertStopped(session, stem, sidecar.pid);
    });
  }
});
