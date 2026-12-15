// A target `dotnet` REFUSES without failing.
//
// Discovery reads a non-zero exit as "the enumeration went wrong" and anything
// else as an answer. `dotnet` does not always honour that split. A solution
// file that names its projects but declares no solution configuration — the
// shape a hand-written or half-migrated `.sln` has — restores nothing, builds
// nothing and lists nothing, then exits ZERO, saying only:
//
//   NuGet.targets(198,5): warning : Unable to find a project to restore! [<sln>]
//
// Read as a successful empty enumeration, that replaces the tree with nothing
// and leaves the user in front of VS Code's own empty state — "No tests have
// been found in this workspace yet", offering to install a test extension,
// which is the one remedy that cannot help. The extension log said
// `Test discovery: 0 item(s) from 1 target(s)` and nothing else.
//
// [TEST-MTP-MODULES] states the rule this suite holds every runner to: "A scan
// that went wrong and found nothing is NOT an empty answer." The distinction
// that matters is between a target `dotnet` refused and one it accepted, so the
// refusal and the recovery are asserted over the SAME project — a refusal read
// off a diagnostic must never turn an ordinary solution into an error row. The
// other side, a solution that truly holds no test staying a truthful empty
// tree, is owned by `test-explorer-mtp-sweeps.test.ts`.
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import type { SharpLspExtensionApi } from '../../extension.js';
import { listTests } from '../../test-discovery.js';
import type { TestListing } from '../../test-listing-model.js';
import { parseListingDiagnostics } from '../../test-listing.js';
import {
  buildProjectXml,
  createSolution,
  dotnet,
  projectXml,
  writeProject,
  XUNIT_PACKAGES,
} from './dotnet-project-kit';
import {
  collectLeafIds,
  discoverIntoEmptyTree,
  discoverSolution,
  errorTextOf,
  rootsOf,
} from './test-explorer-kit';
import { loggedLine } from './log-kit';
import { FIXTURE_BUILD_MS } from './test-timeouts';
import { useScratchParent } from './test-explorer-harness';
import { testApp } from './app-kit.js';

/** One real xUnit test — the test the refusal loses. */
const TEST_SOURCE = [
  'using Xunit;',
  '',
  'namespace Cs.Refused.Fixtures',
  '{',
  '    public class CalculatorTests',
  '    {',
  '        [Fact] public void Adds_TwoNumbers() => Assert.Equal(3, 1 + 2);',
  '    }',
  '}',
  '',
].join('\n');

/** A real xUnit test project `name` under `root`, its one source file holding `source`. */
function xunitProject(root: string, name: string, source: string): string {
  return writeProject(
    path.join(root, name),
    `${name}.csproj`,
    projectXml(XUNIT_PACKAGES),
    'CalculatorTests.cs',
    source,
  );
}

/** A named xunit test project under `parent`'s `leaf` directory, with its root. */
function xunitProjectUnder(
  parent: string,
  leaf: string,
  name: string,
): { readonly root: string; readonly project: string } {
  const root = path.join(parent, leaf);
  return { root, project: xunitProject(root, name, TEST_SOURCE) };
}

/** One listing's shape: exactly `names`, the ok flag, and `assemblies` attributed. */
function assertListingVerdict(
  listing: TestListing,
  names: readonly string[],
  namesWhy: string,
  ok: boolean,
  okWhy: string,
  assemblies: number,
  assembliesWhy: string,
): void {
  assert.deepStrictEqual([...listing.names], names, namesWhy);
  assert.equal(listing.ok, ok, okWhy);
  assert.equal(listing.byAssembly.length, assemblies, assembliesWhy);
}

/** `warnings` carries `text` — `why` names it, with the whole warning text. */
function assertWarningCarries(warnings: string, text: string, why: string): void {
  assert.ok(warnings.includes(text), `${why}: ${warnings}`);
}

/** The id the tree must carry once the solution is one `dotnet` accepts. */
const EXPECTED_ID = 'Cs.Refused.Fixtures.CalculatorTests.Adds_TwoNumbers';

/** The words NuGet uses when a solution resolved no project at all. */
const REFUSAL = 'Unable to find a project to restore';

/**
 * A real `.sln` naming `projectPath` and declaring NO solution configuration.
 *
 * Written rather than produced by `dotnet new sln`, because the CLI cannot
 * produce this shape and it is the shape that causes the bug: the `Global`
 * section carries neither `SolutionConfigurationPlatforms` nor
 * `ProjectConfigurationPlatforms`, so the solution resolves zero buildable
 * projects. Format Version 12.00 and the C# project type GUID are the real
 * ones — this is a solution file Visual Studio and `dotnet sln list` both read.
 */
function writeUnconfiguredSolution(root: string, name: string, projectPath: string): string {
  const solutionPath = path.join(root, `${name}.sln`);
  fs.writeFileSync(
    solutionPath,
    [
      'Microsoft Visual Studio Solution File, Format Version 12.00',
      `Project("{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}") = "${name}", "${projectPath}", ` +
        '"{00000000-0000-0000-0000-000000000001}"',
      'EndProject',
      'Global',
      'EndGlobal',
      '',
    ].join('\n'),
    'utf8',
  );
  return solutionPath;
}

suite('Test Explorer e2e — a target dotnet refuses without failing', () => {
  const app = testApp();
  let api: SharpLspExtensionApi;
  let parent: string;

  const scratch = useScratchParent('sharplsp-refusals-');
  setup(() => {
    ({ api, root: parent } = scratch());
  });

  test('a solution dotnet restores nothing from explains itself instead of going blank', async function () {
    this.timeout(FIXTURE_BUILD_MS * 2);

    const { root, project } = xunitProjectUnder(parent, 'refused', 'RefusedTests');
    const unconfigured = writeUnconfiguredSolution(
      root,
      'Refused',
      path.join('RefusedTests', 'RefusedTests.csproj'),
    );

    // 1. The listing itself. `dotnet` exits ZERO here, so the exit code cannot
    //    be what tells discovery the target was refused — the diagnostic is.
    const refused = await listTests(app, unconfigured);
    assertListingVerdict(
      refused,
      [],
      'a refused solution lists nothing',
      false,
      'and is NOT a truthful empty answer, whatever the exit code said',
      0,
      'and attributes no assembly',
    );
    assertWarningCarries(
      refused.warnings.join('\n'),
      REFUSAL,
      "dotnet's own words reach the caller",
    );

    // 2. The same solution through the Testing view: one error row carrying the
    //    diagnostic AND the remedy, never a blank tree ([TEST-MTP-MODULES]).
    await discoverIntoEmptyTree(api, unconfigured);
    const rows = rootsOf(api.testController.items);
    assert.equal(
      rows.length,
      1,
      `one row — the error — got: ${rows.map((row) => row.label).join(' | ')}`,
    );
    const message = errorTextOf(rows[0]);
    assert.ok(message.includes(REFUSAL), `the row carries the REAL diagnostic: ${message}`);
    assert.ok(/select solution/i.test(message), `and offers the remedy: ${message}`);
    assert.equal(rows[0]?.children.size, 0, 'the error row is a leaf');
    assert.deepStrictEqual(
      collectLeafIds(api.testController.items).filter((id) => id === EXPECTED_ID),
      [],
      'and no test is invented for a solution that enumerated none',
    );

    // 3. Recovery, over the SAME project: a solution `dotnet` accepts still
    //    enumerates. The refusal must be read off the diagnostic alone, so an
    //    ordinary solution can never be mistaken for one.
    const recovered = await createSolution(root, 'Recovered', [project]);
    const ids = await discoverSolution(api, recovered, [EXPECTED_ID]);
    assert.ok(ids.includes(EXPECTED_ID), `the test the refusal lost is back: ${ids.join(' | ')}`);
    assert.deepStrictEqual(
      rootsOf(api.testController.items)
        .filter((row) => row.error !== undefined)
        .map((row) => row.label),
      [],
      'and the error row is gone',
    );
  });
});

/** A library with no test of any kind — something to enumerate and find nothing in. */
const LIBRARY_SOURCE =
  'namespace Core;\n\npublic static class Calculator\n{\n    public static int Add(int a, int b) => a + b;\n}\n';

/**
 * Two packages with published advisories, audited at the lowest level so the
 * warning is certain to fire. Real versions and real advisories: a synthetic
 * warning would not prove the listing path forwards the shape NuGet emits.
 */
const VULNERABLE_PACKAGES = [
  { id: 'System.Net.Http', version: '4.3.0' },
  { id: 'System.Text.RegularExpressions', version: '4.3.0' },
];

/** The listing command discovery runs, verbatim — for asserting a test's premise. */
const LISTING_ARGS = [
  'test',
  '--list-tests',
  '--nologo',
  '--verbosity',
  'quiet',
  '-p:VsTestUseMSBuildOutput=false',
];

suite('Test Explorer e2e — a refusal is told apart from an ordinary diagnostic', () => {
  const app = testApp();
  let api: SharpLspExtensionApi;
  let parent: string;

  const scratch = useScratchParent('sharplsp-refusal-kinds-');
  setup(() => {
    ({ api, root: parent } = scratch());
  });

  test('a healthy solution carrying a package advisory keeps its truthful empty tree', async function () {
    this.timeout(FIXTURE_BUILD_MS * 2);

    // A library solution with a REAL NU1903 advisory. It has no test, which is
    // the truth, and it restored and built perfectly well — so the empty tree
    // is the right answer and an error row would be a lie about a healthy
    // solution. The first cut of the refusal classifier treated every warning
    // as a refusal and turned exactly this into "Test discovery failed".
    const root = path.join(parent, 'advisory');
    writeProject(
      path.join(root, 'Core'),
      'Core.csproj',
      buildProjectXml({
        packages: VULNERABLE_PACKAGES,
        properties: { NuGetAudit: 'true', NuGetAuditLevel: 'low' },
      }),
      'Calculator.cs',
      LIBRARY_SOURCE,
    );
    const solution = await createSolution(root, 'Advisory', [path.join(root, 'Core')]);

    // The premise, asserted rather than assumed: this listing really does carry
    // a coded NuGet warning. Without this the test would still pass on a
    // machine where the advisory never fired, and would prove nothing at all.
    const output = await dotnet([...LISTING_ARGS, solution], root);
    assert.ok(
      output.includes(': warning NU'),
      `the fixture must actually emit a coded NuGet warning, got: ${output.slice(0, 400)}`,
    );

    const listing = await listTests(app, solution);
    assert.equal(
      listing.ok,
      true,
      `a solution that restored and built is a truthful empty answer: ${listing.warnings.join('\n')}`,
    );
    assert.deepStrictEqual([...listing.names], [], 'and it lists nothing, because it has nothing');
    assert.deepStrictEqual([...listing.warnings], [], 'and an advisory is not a discovery failure');

    // And in the view: no row at all, not an error row.
    await discoverIntoEmptyTree(api, solution);
    const rows = rootsOf(api.testController.items);
    assert.deepStrictEqual(
      rows.map((row) => `${row.label}: ${errorTextOf(row)}`),
      [],
      'the Testing view shows no row for a healthy solution with no test',
    );
  });

  test('a sibling that fails to build keeps the tests that listed and says why the rest are missing', async function () {
    this.timeout(FIXTURE_BUILD_MS * 2);

    // Two test projects, one of which does not compile. `dotnet` exits
    // non-zero having listed the other one, and that partial listing is kept
    // ([TEST-DISCOVERY-FQN]). On Windows a counted build collided on its log
    // and failed exactly like this, and its tests vanished without a word (#507).
    const { root, project: listed } = xunitProjectUnder(parent, 'partial', 'ListedTests');
    const broken = xunitProject(root, 'BrokenTests', 'this is deliberately not compilable C#');
    const solution = await createSolution(root, 'Partial', [listed, broken]);

    // 1. The listing keeps what enumerated, and carries the compiler's reason.
    const partial = await listTests(app, solution);
    assertListingVerdict(
      partial,
      [EXPECTED_ID],
      'the project that built still lists',
      true,
      'a partial listing is kept, never thrown away',
      1,
      'attributed to the one assembly that built',
    );
    const warnings = partial.warnings.join('\n');
    assertWarningCarries(warnings, 'BrokenTests.csproj', 'the failed project is named');
    assertWarningCarries(warnings, 'error CS', `with the compiler's own error`);

    // 2. The Testing view shows the test that listed, and the log says why the
    //    sibling's tests are not beside it.
    await discoverIntoEmptyTree(api, solution);
    assert.deepStrictEqual(
      collectLeafIds(api.testController.items),
      [EXPECTED_ID],
      'the view shows the test that listed',
    );
    await loggedLine(
      (line) => line.includes('Test discovery (') && line.includes('BrokenTests.csproj'),
      'a discovery log line naming the project that failed to build',
    );
  });

  test('the classifier separates a refusal from a report about a project that built', function () {
    // Verbatim lines from real `dotnet test --list-tests` runs on SDK 10.0.303.
    const refusal =
      '/Users/x/.dotnet/sdk/10.0.303/NuGet.targets(198,5): warning : ' +
      'Unable to find a project to restore! [/tmp/Refused.sln]';
    const advisory =
      "/tmp/Core/Core.csproj : warning NU1903: Package 'System.Net.Http' 4.3.0 has a " +
      'known high severity vulnerability, https://github.com/advisories/GHSA-7jgj-8wvc-jh57 ' +
      '[/tmp/Vuln.slnx]';
    const pruning =
      '/tmp/Core/Core.csproj : warning NU1510: PackageReference System.Net.Http will not ' +
      'be pruned. Consider removing this package from your dependencies, as it is likely ' +
      'unnecessary. [/tmp/Vuln.slnx]';
    const compileError =
      '/tmp/Core/Calculator.cs(4,17): error CS1002: ; expected [/tmp/Core.csproj]';
    const ambiguous =
      'MSBUILD : error MSB1011: Specify which project or solution file to use because ' +
      'this folder contains more than one project or solution file.';

    // A BARE warning is the build system saying it did nothing.
    assert.deepStrictEqual(parseListingDiagnostics(refusal), [refusal], 'a bare warning refuses');
    // A CODED warning is a report about a project that WAS processed.
    assert.deepStrictEqual(parseListingDiagnostics(advisory), [], 'an advisory does not refuse');
    assert.deepStrictEqual(parseListingDiagnostics(pruning), [], 'nor does a pruning hint');
    // Errors always refuse, coded or not.
    assert.deepStrictEqual(
      parseListingDiagnostics(compileError),
      [compileError],
      'CS error refuses',
    );
    assert.deepStrictEqual(parseListingDiagnostics(ambiguous), [ambiguous], 'MSB error refuses');

    // Mixed output: the refusal is found among reports that must be ignored,
    // and a repeated line is reported once.
    const mixed = [advisory, pruning, refusal, advisory, 'Test run for /tmp/x.dll (net10.0)'].join(
      '\n',
    );
    assert.deepStrictEqual(parseListingDiagnostics(mixed), [refusal], 'only the refusal survives');
    assert.deepStrictEqual(parseListingDiagnostics(''), [], 'empty output has no diagnostic');
    assert.deepStrictEqual(
      parseListingDiagnostics('Cs.Fixtures.Tests.Adds_TwoNumbers'),
      [],
      'a test name is never a diagnostic',
    );
  });
});
