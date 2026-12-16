/**
 * Discovering the tests of Microsoft.Testing.Platform modules.
 *
 * The VSTest path builds with `dotnet test --list-tests` and then asks
 * `dotnet vstest` for the names. This path does the same two things with the
 * MTP commands: `dotnet build` first, then the built MODULE is asked directly.
 *
 * `dotnet test` cannot be used here. It does not forward the `json` argument of
 * `--list-tests` (dotnet/sdk#49754), and the text listing it does forward is
 * display names — which MSTest renders as the BARE method name, the same defect
 * as issue #180. `dotnet exec` runs a module on every platform, with no apphost
 * and no execute bit.
 *
 * Nothing here throws. A module that cannot be listed adds a warning and leaves
 * every other module alone.
 *
 * Implements [TEST-MTP-DISCOVERY].
 */

import { extensionOf, fileNameOf, samePath } from './paths';
import { DOTNET_TIMEOUT_MS, type DotnetRun } from './dotnet-process.js';
import { runModule } from './test-mtp-report.js';
import {
  XUNIT_LIST_OPTIONS,
  parseXunitTestList,
  rejectedXunitOption,
  type MtpCli,
} from './test-mtp-cli.js';
import {
  joinRunners,
  mergeMultiTargeted,
  type MtpModuleRun,
  type TestAssemblyListing,
  type TestListing,
  type TestLocation,
} from './test-listing-model.js';
import {
  mtpIds,
  mtpLocationsById,
  mtpUidsById,
  parseMtpTestList,
  rejectedMtpOption,
  type MtpTest,
} from './test-mtp.js';
import {
  builtMtpProjects,
  evaluatedMtpProjects,
  probeMtpProjects,
  probeScan,
  projectsOf,
  referencesVsTestSdk,
  scanMtpProjects,
  type MtpProject,
  type MtpProjectScan,
} from './test-mtp-modules.js';
import type { App } from './app.js';

/** The module's own arguments asking for its tests as JSON, and nothing else. */
const LIST_OPTIONS: readonly string[] = ['--list-tests', 'json', '--no-banner', '--no-ansi'];

/** The `dotnet exec` argument vector that lists a module's tests. */
export function listArgs(modulePath: string): string[] {
  return ['exec', modulePath, ...LIST_OPTIONS];
}

/** One module's tests, plus whatever went wrong asking for them. */
interface ModuleListing {
  readonly tests: readonly MtpTest[];
  readonly warnings: readonly string[];
  /** The command line the module was observed to answer, when one was. */
  readonly cli: MtpCli | undefined;
}

/** Run `--list-tests json` against one module. */
async function listModule(
  app: App,
  modulePath: string,
  cwd: string,
  timeoutMs: number,
): Promise<ModuleListing> {
  const run = await runModule(app, modulePath, LIST_OPTIONS, cwd, { timeoutMs });
  const output = `${run.stdout}\n${run.stderr}`;
  const rejected = rejectedMtpOption(output);
  if (rejected !== undefined) {
    return {
      tests: [],
      cli: undefined,
      warnings: [
        `${fileNameOf(modulePath)} rejected ${rejected}. ` +
          'Its Microsoft.Testing.Platform version is older than 2.3, which is the first ' +
          'to list tests as JSON. Update the test framework package.',
      ],
    };
  }
  // `xunit.v3` 4.0.1+ ships its own runner console and refuses every MTP
  // option, this one included. The module still lists its tests — through ITS
  // command — so stopping here would rebuild the empty Testing view of #581.
  if (rejectedXunitOption(output) !== undefined)
    return await listXunitModule(app, modulePath, cwd, timeoutMs);
  return { ...moduleListing(modulePath, run), cli: 'mtp' };
}

/** Run `-list full/json` against an xunit.v3 runner module. */
async function listXunitModule(
  app: App,
  modulePath: string,
  cwd: string,
  timeoutMs: number,
): Promise<ModuleListing> {
  const run = await runModule(app, modulePath, XUNIT_LIST_OPTIONS, cwd, { timeoutMs });
  const listing = parseXunitTestList(run.stdout);
  const failure =
    listing.tests.length === 0 && run.failed
      ? [`${fileNameOf(modulePath)} listed no test: ${run.errorMessage ?? 'no detail'}`]
      : [];
  return { tests: listing.tests, warnings: [...listing.warnings, ...failure], cli: 'xunit' };
}

/** Distinguish a valid empty document from a failed or incomplete listing. */
function moduleListing(modulePath: string, run: DotnetRun): ModuleListing {
  const listing = parseMtpTestList(run.stdout);
  // MTP exit 8 means no tests. Trust it only with a complete, valid empty
  // document; crashes, truncated output and malformed nodes must keep the tree.
  const empty =
    listing.tests.length === 0 &&
    listing.warnings.length === 0 &&
    !run.killed &&
    (!run.failed || run.exitCode === 8);
  const failure =
    listing.tests.length === 0 && run.failed && !empty
      ? [`${fileNameOf(modulePath)} listed no test: ${run.errorMessage ?? 'no detail'}`]
      : [];
  return {
    tests: listing.tests,
    warnings: [...listing.warnings, ...failure],
    cli: 'mtp',
  };
}

/**
 * `module` with the uids its CURRENT build reports, or unchanged when the
 * listing fails. A valid empty listing clears its previous uids. A uid may hash
 * more than the test's name — `xunit.v3`
 * hashes a theory row's data — so a rebuilt module's uids are read off the
 * rebuilt module, never off the discovery that preceded the edit
 * ([TEST-MTP-RUN]).
 */
export async function relistModule(
  app: App,
  module: MtpModuleRun,
  cwd: string,
  timeoutMs: number,
): Promise<MtpModuleRun> {
  const listed = await listModule(app, module.modulePath, cwd, timeoutMs);
  if (listed.tests.length === 0 && listed.warnings.length > 0) return module;
  return {
    ...module,
    uidsById: mtpUidsById(listed.tests),
    ...(listed.cli === undefined ? {} : { cli: listed.cli }),
  };
}

/** The tree root and the run plan one module contributes. */
interface ModuleResult {
  readonly assembly: TestAssemblyListing;
  readonly run: MtpModuleRun;
  readonly locations: ReadonlyMap<string, TestLocation>;
  readonly warnings: readonly string[];
}

/** Where a sweep's modules came from, and how long each `dotnet` call may take. */
interface SweepContext {
  /** The discovery target: the build that produces every module listed. */
  readonly target: string;
  readonly cwd: string;
  readonly timeoutMs: number;
}

/** List one module and shape what it reported for both the tree and the run. */
async function scanModule(
  app: App,
  modulePath: string,
  sweep: SweepContext,
): Promise<ModuleResult> {
  const listed = await listModule(app, modulePath, sweep.cwd, sweep.timeoutMs);
  return {
    assembly: {
      name: fileNameOf(modulePath, extensionOf(modulePath)),
      path: modulePath,
      names: mtpIds(listed.tests),
    },
    run: {
      modulePath,
      buildTarget: sweep.target,
      uidsById: mtpUidsById(listed.tests),
      ...(listed.cli === undefined ? {} : { cli: listed.cli }),
    },
    locations: mtpLocationsById(listed.tests),
    warnings: listed.warnings,
  };
}

/** Every module of every MTP project the scan found. */
function modulesOf(projects: readonly MtpProject[]): string[] {
  return projects.flatMap((project) => [...project.modules]);
}

/** Merge one module's locations into the sweep-wide map, first report winning. */
function collectLocations(
  into: Map<string, TestLocation>,
  from: ReadonlyMap<string, TestLocation>,
): void {
  for (const [id, location] of from) {
    if (!into.has(id)) into.set(id, location);
  }
}

/**
 * Enumerate every MTP test of `target`, building it first.
 *
 * `ok` says whether an EMPTY result can be trusted, because that is what
 * decides whether the caller blanks the Testing view. A target with no MTP
 * project at all is a truthful empty answer; a target whose modules all failed
 * to list, or whose build `dotnet` refused outright, is not.
 */
export const listMtpTests = sweepOf(scanMtpProjects);

/** Lists ONE VSTest project; the VSTest passes live in `test-discovery.ts`. */
export type VsTestLister = (projectFile: string) => Promise<TestListing>;

/**
 * The listing when MSBuild already names an MTP project in `target`, before any
 * VSTest pass runs; `undefined` when it names none, so the caller runs the
 * VSTest passes it always ran.
 *
 * On the .NET 10 SDK the VSTest target REFUSES an MTP project outright
 * ("Testing with VSTest target is no longer supported"), so a target whose
 * package graph holds Microsoft.Testing.Platform must never pay that pass for
 * it: its modules go straight to the runner that can answer (#581). A VSTest
 * test project BESIDE them is still VSTest's, and is listed on its own so the
 * refused pass never reaches the MTP one. Spec: [TEST-MTP-DETECT].
 */
export async function mtpBeforeVstest(
  app: App,
  target: string,
  cwd: string,
  options: { readonly timeoutMs: number; readonly noBuild: boolean; readonly vstest: VsTestLister },
): Promise<TestListing | undefined> {
  const { timeoutMs, noBuild } = options;
  const found = await evaluatedMtpProjects(app, target, timeoutMs);
  if (found.projects.length === 0) return undefined;
  const scan = noBuild
    ? await builtMtpProjects(app, target, timeoutMs)
    : await probeScan(app, found, target, cwd, timeoutMs);
  const mtp = await listScanned(app, scan, { target, cwd, timeoutMs });
  const beside = await vstestProjectsBeside(app, target, found.projects, timeoutMs);
  const vstest: TestListing[] = [];
  // One at a time: parallel builds of a shared dependency race on its `obj`.
  for (const project of beside) vstest.push(await options.vstest(project));
  return joinRunners(mtp, vstest);
}

/** The VSTest test projects of `target` that MSBuild did not name MTP modules. */
async function vstestProjectsBeside(
  app: App,
  target: string,
  mtp: readonly MtpProject[],
  timeoutMs: number,
): Promise<string[]> {
  const projects = await projectsOf(app, target, timeoutMs);
  return projects.filter(
    (project) =>
      !mtp.some((one) => samePath(one.projectFile, project)) && referencesVsTestSdk(project),
  );
}

/**
 * Enumerate every MTP test of a target the VSTest passes have just restored.
 *
 * Unlike {@link listMtpTests} it builds only when a project turns out to BE an
 * MTP test module: this runs after every VSTest sweep that attributed no
 * assembly, so a library solution or a VSTest solution that failed to build
 * must not pay a second build for a probe that finds nothing. Spec:
 * [TEST-MTP-DETECT].
 */
export const probeMtpTests = sweepOf(probeMtpProjects);

/** [TEST-REACTIVITY-BUILD]: list completed outputs without starting another build. */
export const listBuiltMtpTests = sweepOf(
  async (app, target, _cwd, timeoutMs) => await builtMtpProjects(app, target, timeoutMs),
);

/** Finds a target's MTP projects. */
type ProjectScan = (
  app: App,
  target: string,
  cwd: string,
  timeoutMs: number,
) => Promise<MtpProjectScan>;

/** A sweep that lists every test of the MTP projects `scan` finds in its target. */
function sweepOf(
  scan: ProjectScan,
): (app: App, target: string, cwd: string, timeoutMs?: number) => Promise<TestListing> {
  return async (app, target, cwd, timeoutMs = DOTNET_TIMEOUT_MS) =>
    await listScanned(app, await scan(app, target, cwd, timeoutMs), { target, cwd, timeoutMs });
}

/** What every module of a sweep reported, gathered for the tree and the run. */
interface Gathered {
  readonly byAssembly: TestAssemblyListing[];
  readonly runs: MtpModuleRun[];
  readonly locations: Map<string, TestLocation>;
  readonly warnings: string[];
}

/** List each module in turn; one module's failure never stops the next. */
async function gather(
  app: App,
  modules: readonly string[],
  sweep: SweepContext,
  warnings: readonly string[],
): Promise<Gathered> {
  const gathered: Gathered = {
    byAssembly: [],
    runs: [],
    locations: new Map(),
    warnings: [...warnings],
  };
  for (const modulePath of modules) {
    const scanned = await scanModule(app, modulePath, sweep);
    gathered.warnings.push(...scanned.warnings);
    gathered.byAssembly.push(scanned.assembly);
    gathered.runs.push(scanned.run);
    collectLocations(gathered.locations, scanned.locations);
  }
  return gathered;
}

/** List every module a project scan found. */
async function listScanned(
  app: App,
  scan: MtpProjectScan,
  sweep: SweepContext,
): Promise<TestListing> {
  const modules = modulesOf(scan.projects);
  const { byAssembly, runs, locations, warnings } = await gather(
    app,
    modules,
    sweep,
    scan.warnings,
  );
  const names = [...new Set(byAssembly.flatMap((assembly) => [...assembly.names]))];
  return {
    names,
    // Nothing found is a truthful answer only when nothing went wrong finding
    // it: a build `dotnet` refused (MSB1011) must reach the user as an error
    // row, never as an empty tree.
    ok: names.length > 0 || warnings.length === 0,
    warnings,
    byAssembly: mergeMultiTargeted(byAssembly.filter((assembly) => assembly.names.length > 0)),
    mtp: {
      modules: runs.map((run) => ({
        ...run,
        buildTarget:
          scan.projects.find((project) =>
            project.modules.some((module) => samePath(module, run.modulePath)),
          )?.projectFile ?? run.buildTarget,
      })),
    },
    locations,
  };
}
