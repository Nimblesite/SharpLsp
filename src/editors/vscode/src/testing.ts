import * as vscode from 'vscode';
import { effect } from './signals';
import { error, info, warn } from './log';
import { getErrorMessage } from './utils';
import { failedListing } from './test-discovery';
import type { TestListing } from './test-listing-model';
import { listLocatedTests, onDiscoveryInputs } from './test-source-locations';
import { runnersFor, runRouted } from './test-run-routes';
import { makeAssemblyItem, makeErrorItem, makeTestItem, type ItemContext } from './test-items';
import {
  cancelled,
  runOptions,
  type RunInvocation,
  type TestRunOptions,
  type TestRunOutcome,
} from './test-execution';
import { debugRequest, type DebugRequestHost } from './test-debug-request';
import { registerRunProfiles, type RunProfileHandlers } from './test-profiles';
import {
  addCoverage,
  cachedFrom,
  freshCoverageDir,
  reportAll,
  reportOutcome,
  type CachedTestResult,
} from './test-reporting';
import { DebouncedTrigger, DotnetQueue, NewestJob } from './test-queue';
import { TestResultCache } from './test-result-cache';
import { cancellationSignal } from './dotnet-process';
import { discoveryTargets, dirOf, filterIdsFor, runCwd, runTarget } from './test-targets';
import { collectRequestedTests } from './test-tree';
import { FrameworkIndex } from './test-frameworks';
import {
  FrameworkProfiles,
  runFrameworkProfile,
  type FrameworkRunHost,
} from './test-framework-runs';
import {
  clearFailedBuildDiscovery,
  currentFrameworks,
  currentRunners,
  listNoBuildWithBackoff,
  type Sweep,
  type TestTreeSnapshot,
} from './test-state';
import type { App } from './app.js';

export { buildFilterArgs } from './test-execution';
export type { CachedTestResult } from './test-reporting';

/** Collapse solution changes into one discovery sweep. */
const DISCOVERY_DEBOUNCE_MS = 1_000;

/**
 * VS Code Testing API controller (Assembly → Namespace → Class → Test).
 * Supports xUnit, NUnit, MSTest, Expecto, and FsCheck across VSTest and MTP.
 * Implements [TEST-EXPLORER], [TEST-REACTIVITY], and [TEST-RUN-TRX].
 */
export class SharpLspTestController {
  private readonly controller: vscode.TestController;
  private readonly runProfiles: vscode.TestRunProfile[] = [];
  private readonly results: TestResultCache;
  private readonly subscriptions: (() => void)[] = [];
  private readonly discoveryDebounce = new DebouncedTrigger();
  private disposed = false;
  /** One `dotnet` invocation at a time, discovery and runs alike. */
  private readonly dotnetQueue = new DotnetQueue();
  /** The newest sweep: awaiting a superseded one waits for it. */
  private readonly sweeps = new NewestJob();
  /** One `Run on <tfm>` profile per multi-targeted framework ([NETFX-TEST-PROFILES]). */
  private readonly frameworkRuns: FrameworkProfiles;

  /** Centralized reactive results Signal ([VSCODE-REACTIVITY-STATE]). */
  public readonly resultsSignal: App['testResults'];

  /** Fires after any test run completes and results are cached. */
  public readonly onResultsChanged: TestResultCache['onChanged'];

  /** Queue `work` behind any `dotnet` invocation already in flight. */
  private async enqueue<T>(work: () => Promise<T>): Promise<T> {
    return await this.dotnetQueue.enqueue(work);
  }

  /** Cancel any pending debounced discovery sweep without starting it (#693). */
  public cancelScheduledDiscovery(): void {
    this.discoveryDebounce.cancel();
  }

  /** Resolve once no debounced discovery or `dotnet` invocation is outstanding. */
  public async whenIdle(): Promise<void> {
    await this.discoveryDebounce.whenSettled();
    await this.dotnetQueue.whenIdle();
  }

  /** Look up the last known result for a fully qualified test name. */
  public getResult(fullyQualifiedName: string): CachedTestResult | undefined {
    return this.results.get(fullyQualifiedName);
  }
  /** All cached results keyed by fully qualified test name. */
  public get cachedResults(): ReadonlyMap<string, CachedTestResult> {
    return this.results.all;
  }
  /** Discovered test items (delegates to the underlying TestController). */
  public get items(): vscode.TestItemCollection {
    return this.controller.items;
  }
  /** Testing API controller every run is created on ([TEST-RUN-OUTPUT]). */
  public get testing(): vscode.TestController {
    return this.controller;
  }
  /** Registered Run, Debug, and Run-with-Coverage profiles. */
  public get profiles(): readonly vscode.TestRunProfile[] {
    return this.runProfiles;
  }
  /** The `Run on <tfm>` profiles, in framework order ([NETFX-TEST-PROFILES]). */
  public get frameworkProfiles(): readonly vscode.TestRunProfile[] {
    return this.frameworkRuns.all;
  }

  /** Create a TestItem for `fullName` without adding it to the tree. */
  public createItem(fullName: string, uri: vscode.Uri): vscode.TestItem {
    return makeTestItem({ controller: this.controller, uri, locations: undefined }, fullName);
  }

  constructor(private readonly app: App) {
    this.results = new TestResultCache(app);
    this.resultsSignal = app.testResults;
    this.onResultsChanged = this.results.onChanged;
    this.controller = vscode.tests.createTestController(
      'sharplsp.testController',
      'SharpLsp Tests',
    );
    this.runProfiles.push(...registerRunProfiles(app, this.controller, this.profileHandlers()));
    this.frameworkRuns = new FrameworkProfiles(
      this.controller,
      async (framework, request, token) => {
        await runFrameworkProfile(app, this.frameworkHost(), framework, request, token);
      },
    );
    // Revealing or refreshing the view engages discovery.
    this.controller.refreshHandler = async (): Promise<void> => {
      await this.activateAndDiscover();
    };
    this.controller.resolveHandler = async (item): Promise<void> => {
      if (item === undefined) {
        await this.activateAndDiscover();
      }
    };
    this.subscriptions.push(
      app.solutionPath.subscribe(() => {
        clearFailedBuildDiscovery(app);
        this.results.clear();
      }),
      onDiscoveryInputs(app, () => {
        if (app.testDiscoveryActive.peek()) this.scheduleDiscovery();
      }),
      effect(() => {
        const tree = app.testTree.value;
        if (tree !== undefined) this.renderTree(tree);
      }),
      app.buildCompleted.subscribe((revision) => {
        this.discoveryDebounce.cancel();
        void this.refreshAfterBuild(revision).catch((cause: unknown) => {
          error(app, `Reactive test discovery after build failed: ${getErrorMessage(cause)}`);
        });
      }),
    );
  }

  /** Mark the Test Explorer active and run a discovery sweep. */
  public async activateAndDiscover(): Promise<void> {
    this.app.testDiscoveryActive.value = true;
    await this.discover();
  }

  public dispose(): void {
    this.disposed = true;
    for (const stop of this.subscriptions) stop();
    this.discoveryDebounce.cancel();
    for (const profile of this.runProfiles) profile.dispose();
    this.frameworkRuns.dispose();
    this.results.dispose();
    this.controller.dispose();
  }

  /** Finish every building target before listing outputs. [TEST-REACTIVITY-BUILD] */
  private async refreshAfterBuild(revision: number): Promise<void> {
    await this.whenIdle();
    if (!this.disposed && revision === this.app.buildCompleted.value) await this.discover(true);
  }

  /** Debounced trigger for reactive re-discovery on solution change. */
  private scheduleDiscovery(): void {
    this.discoveryDebounce.schedule(DISCOVERY_DEBOUNCE_MS, async () => {
      try {
        await this.discover();
      } catch (cause: unknown) {
        error(this.app, `Reactive test discovery failed: ${getErrorMessage(cause)}`);
      }
    });
  }

  /**
   * Discover every target and publish its tree and runners in ONE queued job.
   * Superseded sweeps await the newest result; failed sweeps keep the old tree.
   * Build completions list existing outputs and skip unchanged failing targets.
   * [TEST-REACTIVITY] [TEST-REACTIVITY-BUILD] [TEST-MTP-ROUTING]
   */
  public async discover(noBuild = false): Promise<void> {
    this.discoveryDebounce.cancel();
    const generation = this.app.testDiscoveryGeneration.peek() + 1;
    this.app.testDiscoveryGeneration.value = generation;
    const targets = discoveryTargets(this.app);
    if (!noBuild) clearFailedBuildDiscovery(this.app, targets);
    const job = this.enqueue(async () => {
      const sweep = await this.sweep(targets, generation, noBuild);
      if (sweep === undefined || generation !== this.app.testDiscoveryGeneration.peek()) return;
      if (!this.canReplaceTree(sweep, targets.length)) return;
      this.app.testTree.value = {
        sweep,
        targetCount: targets.length,
        runners: runnersFor(sweep.listings),
        frameworks: new FrameworkIndex(sweep.listings.flatMap((each) => each.byAssembly)),
      };
    });
    await this.sweeps.settle(job);
  }

  /** Enumerate every target; `undefined` when superseded or every `noBuild` target was skipped. */
  private async sweep(
    targets: readonly string[],
    generation: number,
    noBuild: boolean,
  ): Promise<Sweep | undefined> {
    const sweep: Sweep = { items: [], errors: [], listings: [] };
    let executed = 0;
    for (const target of targets) {
      if (generation !== this.app.testDiscoveryGeneration.peek()) return undefined;
      const listing = await this.listTarget(target, noBuild);
      if (listing === undefined) continue;
      executed += 1;
      sweep.listings.push(listing);
      this.rowsFor(target, listing, sweep.items, sweep.errors);
    }
    return noBuild && targets.length > 0 && executed === 0 ? undefined : sweep;
  }

  /** List one target, skipping unchanged or backed-off failing `noBuild` targets (#697). */
  private async listTarget(target: string, noBuild: boolean): Promise<TestListing | undefined> {
    if (noBuild) {
      return await listNoBuildWithBackoff(
        this.app,
        target,
        async () => await this.safeList(target, true),
      );
    }
    const listing = await this.safeList(target, false);
    if (listing.ok || listing.names.length > 0) clearFailedBuildDiscovery(this.app, [target]);
    return listing;
  }

  /** Preserve a standing tree when every target failed; render errors on an empty view. */
  private canReplaceTree(sweep: Sweep, targetCount: number): boolean {
    const anyOk = targetCount === 0 || sweep.listings.some((listing) => listing.ok);
    if (!anyOk && sweep.items.length === 0 && this.controller.items.size > 0) {
      info(
        this.app,
        `Test discovery: every target failed; keeping ${String(
          this.controller.items.size,
        )} item(s) standing`,
      );
      return false;
    }
    return true;
  }

  /** [TEST-REACTIVITY-BUILD]: signal state renders tests and their matching profiles together. */
  private renderTree(snapshot: TestTreeSnapshot): void {
    const { items, errors } = snapshot.sweep;
    this.controller.items.replace([...items, ...errors]);
    this.results.pruneTo([...items, ...errors]);
    this.frameworkRuns.update(snapshot.frameworks.multiTargetFrameworks());
    info(
      this.app,
      `Test discovery: ${String(items.length)} item(s) from ${String(snapshot.targetCount)} target(s)` +
        (errors.length > 0 ? `; ${String(errors.length)} error row(s)` : ''),
    );
  }

  /** Turn one target's listing into tree rows, or into the row that explains it. */
  private rowsFor(
    target: string,
    listing: TestListing,
    items: vscode.TestItem[],
    errors: vscode.TestItem[],
  ): void {
    const context: ItemContext = {
      controller: this.controller,
      uri: vscode.Uri.file(dirOf(target)),
      locations: listing.locations,
    };
    if (!listing.ok && listing.names.length === 0) {
      errors.push(makeErrorItem(context, target, listing.warnings));
      return;
    }
    if (listing.byAssembly.length > 0) {
      for (const assembly of listing.byAssembly) items.push(makeAssemblyItem(context, assembly));
      return;
    }
    for (const fqn of listing.names) items.push(makeTestItem(context, fqn));
  }

  /**
   * List one target (inside the sweep's queued job), logging its diagnostics.
   * Never rejects: a listing that threw — e.g. the per-operation configuration
   * request ([TEST-BUILD-CONFIGURATION]) failing while the server stops — becomes
   * the same failed {@link TestListing} the sweep already renders, so reactive
   * discovery stays contained. [TEST-REACTIVITY]
   */
  private async safeList(target: string, noBuild: boolean): Promise<TestListing> {
    try {
      const listing = await listLocatedTests(this.app, target, noBuild);
      for (const warning of listing.warnings) {
        info(this.app, `Test discovery (${target}): ${warning}`);
      }
      return listing;
    } catch (cause: unknown) {
      const reason = `Test discovery (${target}) failed: ${getErrorMessage(cause)}`;
      warn(this.app, reason);
      return failedListing(reason);
    }
  }

  /** The Run and Run-with-Coverage profiles share every step but collection. */
  private async runProfileHandler(
    request: vscode.TestRunRequest,
    token: vscode.CancellationToken,
    coverage: boolean,
  ): Promise<void> {
    const run = this.controller.createTestRun(request);
    const tests = this.collectTests(request);
    for (const test of tests) run.enqueued(test);
    try {
      const filterIds = filterIdsFor(request, tests);
      if (request.include !== undefined && tests.length === 0) return;
      await this.executeInto(run, tests, token, coverage, filterIds);
    } finally {
      run.end();
      this.results.fire();
    }
  }

  /** Invoke `dotnet test` for `tests` and report every outcome onto `run`. */
  private async executeInto(
    run: vscode.TestRun,
    tests: readonly vscode.TestItem[],
    token: vscode.CancellationToken,
    coverage: boolean,
    filterIds: readonly string[],
  ): Promise<void> {
    const cwd = runCwd(this.app);
    if (cwd === undefined) {
      reportAll(run, tests, 'No workspace folder or solution', this.results.writer());
      return;
    }
    if (cancelled(token)) return;
    for (const test of tests) run.started(test);
    const resultsDirectory = coverage ? freshCoverageDir(cwd) : undefined;
    const ids = tests.map((test) => test.id);
    const frameworks = currentFrameworks(this.app).frameworksForIds(ids);
    const outcome = await this.invoke({
      filterIds,
      cwd,
      token,
      coverage,
      resultsDirectory,
      frameworks,
    });
    // ⏹ means STOP: killed invocations are truncated, never cached or painted.
    if (cancelled(token)) return;
    const active = currentFrameworks(this.app);
    reportOutcome(this.app, run, tests, outcome, this.results.writer(), active);
    for (const framework of active.unlistedFrameworks(ids)) {
      info(this.app, `Test run: ${framework} reported no result`);
    }
    if (coverage && resultsDirectory !== undefined) addCoverage(this.app, run, resultsDirectory);
  }

  /** One queued, CANCELLABLE `dotnet test` over the whole selection. */
  private async invoke(request: RunInvocation): Promise<TestRunOutcome> {
    const cancellation = cancellationSignal(request.token);
    const options = runOptions(this.app, request, cancellation.signal);
    try {
      return await this.enqueue(
        async () => await this.dispatch(request.filterIds, request.cwd, options),
      );
    } finally {
      cancellation.dispose();
    }
  }

  /** Send each test of one invocation to the runner that discovered it. */
  private async dispatch(
    ids: readonly string[],
    cwd: string,
    options: TestRunOptions,
  ): Promise<TestRunOutcome> {
    return await runRouted(this.app, currentRunners(this.app), ids, cwd, options);
  }

  /** The three handlers the Test Explorer's profiles invoke. */
  private profileHandlers(): RunProfileHandlers {
    return {
      run: async (request, token) => {
        await this.runProfileHandler(request, token, false);
      },
      debug: async (request, token) => {
        await debugRequest(this.app, this.debugRequestHost(), request, token);
      },
      coverage: async (request, token) => {
        await this.runProfileHandler(request, token, true);
      },
    };
  }

  /** The slice of this controller a `Run on <tfm>` profile needs. */
  private frameworkHost(): FrameworkRunHost {
    return {
      controller: this.controller,
      collect: (request) => this.collectTests(request),
      enqueue: async (work) => await this.enqueue(work),
      frameworks: () => currentFrameworks(this.app),
      report: (run, tests, outcome) => {
        reportOutcome(
          this.app,
          run,
          tests,
          outcome,
          this.results.writer(),
          currentFrameworks(this.app),
        );
        this.results.fire();
      },
      writer: () => this.results.writer(),
    };
  }

  /** The slice of this controller a Debug request needs, read at request time. */
  private debugRequestHost(): DebugRequestHost {
    return {
      controller: this.controller,
      frameworks: currentFrameworks(this.app),
      mtp: currentRunners(this.app).mtp,
      collect: (request) => this.collectTests(request),
      enqueue: async (work) => await this.enqueue(work),
      dispatch: async (ids, cwd, options) => await this.dispatch(ids, cwd, options),
    };
  }

  /** The tests a request selects ({@link collectRequestedTests}). */
  private collectTests(request: vscode.TestRunRequest): vscode.TestItem[] {
    return collectRequestedTests(request, this.controller.items);
  }

  /**
   * Run a single test by id, cache the result, and notify listeners. `cwd`
   * overrides the working directory (the loaded solution's folder by default) —
   * used by callers targeting a project outside the workspace.
   */
  public async runSingle(testId: string, cwd?: string): Promise<CachedTestResult> {
    const folder = cwd ?? runCwd(this.app);
    const result =
      folder === undefined
        ? { outcome: 'notRun' as const, passed: false, message: 'No workspace folder or solution' }
        : await this.runOne(testId, folder, cwd === undefined);
    this.results.set(testId, result);
    this.results.fire();
    return result;
  }

  /** One `dotnet test` invocation restricted to a single fully-qualified name. */
  private async runOne(testId: string, cwd: string, useTarget: boolean): Promise<CachedTestResult> {
    // Only the default cwd implies the loaded solution; an overridden cwd targets a project.
    const target = useTarget ? runTarget(this.app) : undefined;
    const frameworks = currentFrameworks(this.app).frameworksForIds([testId]);
    const options: TestRunOptions = {
      ...(target === undefined ? {} : { target }),
      ...(frameworks.length === 0 ? {} : { frameworks }),
    };
    const outcome = await this.enqueue(async () => await this.dispatch([testId], cwd, options));
    const result = outcome.results.get(testId);
    if (result !== undefined) return cachedFrom(result, currentFrameworks(this.app));
    const message = outcome.failure ?? `No result reported for ${testId}`;
    info(this.app, `Test execution produced no result for ${testId}: ${message}`);
    return { outcome: 'notRun', passed: false, duration: outcome.durationMs, message };
  }
}

/**
 * Register the test controller.
 */
export function registerTestExplorer(
  app: App,
  context: vscode.ExtensionContext,
): SharpLspTestController {
  const controller = new SharpLspTestController(app);
  context.subscriptions.push({
    dispose: () => {
      controller.dispose();
    },
  });
  info(app, 'Test explorer registered');
  return controller;
}
