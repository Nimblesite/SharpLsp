// NUnit refuses a `--filter` naming a test with a SPACE in it, and the run that
// recovers must still run ONLY the selection. Running the whole project instead
// cost a four-framework repository its ten-minute budget on a test nobody chose
// (#705). Real F# and C# projects, on both NUnit adapter generations.
//
// Covers [TEST-FILTER-ESCAPE] and [NETFX-TEST-PROFILES].
import * as assert from 'node:assert/strict';
import { listTests } from '../../test-discovery';
import { runTests, type TestRunOutcome } from '../../test-execution';
import { NUNIT_WHERE_MAX_CHARS, nunitSelectionArgs } from '../../test-filter';
import { runAssemblies } from '../../test-framework-runs';
import { dirOf } from '../../test-mtp-modules';
import { testApp } from './app-kit.js';
import {
  buildProjectXml,
  MTP_NUNIT_PACKAGES,
  NUNIT_PACKAGES,
  type PackageRef,
  writeProject,
} from './dotnet-project-kit';
import { activateWithScratch, teardownFixtureSolution } from './test-explorer-kit';
import { removeDirRecursive } from './test-helpers';
import { FIXTURE_BUILD_MS } from './test-timeouts';

const CLASS = 'Refused.Tests';

/** Names carrying everything the filter, regex, NUnit and MSBuild grammars reserve. */
const FS_SPACED = `${CLASS}.plain words`;
const FS_GRAMMAR = `${CLASS}.F# isn't "odd"; a,b = 50% | (x) & !y ~z`;
const FS_REGEX = `${CLASS}.back\\slash ^a[0]{1}*+? $x`;
const FS_CASE = `${CLASS}.adds case(2,"a b;c'd")`;
const FS_IDS = [FS_SPACED, FS_GRAMMAR, FS_REGEX, FS_CASE];

const FS_SOURCE = `namespace Refused
open NUnit.Framework
[<TestFixture>]
type Tests() =
  [<Test>] member _.\`\`plain words\`\`() = ()
  [<Test>] member _.\`\`plain words, not selected\`\`() = Assert.Fail "never selected"
  [<Test>] member _.\`\`F# isn't "odd"; a,b = 50% | (x) & !y ~z\`\`() = ()
  [<Test>] member _.\`\`back\\slash ^a[0]{1}*+? $x\`\`() = ()
  [<TestCase(2, "a b;c'd")>]
  [<TestCase(3, "other")>]
  member _.\`\`adds case\`\`(a: int, _b: string) = Assert.That(a, Is.EqualTo 2)
`;

const CS_CASE = `${CLASS}.Adds("two words")`;
const CS_SOURCE = `namespace Refused; using NUnit.Framework;
public class Tests {
  [TestCase("two words")] [TestCase("never selected")]
  public void Adds(string text) => Assert.That(text, Is.EqualTo("two words"));
}`;

const LANGUAGES = [
  { language: 'F#', project: 'Refused.fsproj', file: 'Tests.fs', source: FS_SOURCE, ids: FS_IDS },
  {
    language: 'C#',
    project: 'Refused.csproj',
    file: 'Tests.cs',
    source: CS_SOURCE,
    ids: [CS_CASE],
  },
] as const;

/** The adapter whose `test ==` reads spaces, and the one whose does not. */
const ADAPTERS: readonly (readonly [string, readonly PackageRef[]])[] = [
  ['NUnit adapter 4', NUNIT_PACKAGES],
  ['NUnit adapter 6', [...MTP_NUNIT_PACKAGES.slice(0, 2), ...NUNIT_PACKAGES.slice(2)]],
];

/** Exactly `ids` ran, all passed, and the refusal was recovered from. */
function assertOnlySelected(outcome: TestRunOutcome, ids: readonly string[], how: string): void {
  assert.equal(outcome.failure, undefined, `${how}: ${outcome.output}`);
  assert.deepEqual(
    [...outcome.results.keys()].sort(),
    [...ids].sort(),
    `${how} runs the selection and nothing else: ${outcome.output}`,
  );
  for (const id of ids) {
    assert.equal(outcome.results.get(id)?.outcome, 'passed', `${how}: ${id}`);
  }
}

suite('A filter the adapter refuses', () => {
  const app = testApp();

  for (const [adapter, packages] of ADAPTERS) {
    for (const { language, project, file, source, ids } of LANGUAGES) {
      test(`${adapter}, ${language}: the recovery runs only the selected tests`, async function () {
        this.timeout(FIXTURE_BUILD_MS);
        const { api, root } = await activateWithScratch('slsp-refused-filter-');
        try {
          const xml = buildProjectXml({
            packages,
            compileIncludes: language === 'F#' ? [file] : [],
          });
          const target = writeProject(root, project, xml, file, source);
          const listing = await listTests(app, target);
          assert.equal(listing.ok, true, listing.warnings.join('\n'));
          for (const id of ids) assert.ok(listing.names.includes(id), `${id} is discovered`);
          assert.ok(listing.names.length > ids.length, 'the project holds tests nobody selects');

          const all = await runTests(app, ids, dirOf(target), { target });
          assertOnlySelected(all, ids, 'dotnet test');
          const [one = ''] = ids;
          assertOnlySelected(await runTests(app, [one], root, { target }), [one], 'one test');
          const framework = await runAssemblies(app, ['net10.0'], ids, root, { target }, [target]);
          assertOnlySelected(framework, ids, 'dotnet vstest');
        } finally {
          await teardownFixtureSolution(api, root, removeDirRecursive);
        }
      });
    }
  }

  test('the selection NUnit reads is exact, escaped per command, and never too wide', () => {
    assert.deepEqual(nunitSelectionArgs(['N.C.a b', 'N.C.d'], 'vstest'), [
      '--',
      "NUnit.Where=test=~'^N[.]C[.]a b$'||test=~'^N[.]C[.]d$'",
    ]);
    assert.deepEqual(nunitSelectionArgs([`a\\b;50%'^"`], 'vstest'), [
      '--',
      String.raw`NUnit.Where=test=~'^a\\x5Cb\\x3B50\\x25\\x27\\x5E\\x22$'`,
    ]);
    assert.deepEqual(nunitSelectionArgs(['a;b'], 'test'), [
      '--',
      "NUnit.Where=test=~'^a%5C%5Cx3Bb$'",
    ]);
    assert.deepEqual(nunitSelectionArgs([], 'test'), [], 'no selection runs everything');
    const wide = [`N.${'x'.repeat(NUNIT_WHERE_MAX_CHARS)}`];
    assert.deepEqual(nunitSelectionArgs(wide, 'test'), [], 'too wide for one command line');
  });
});
