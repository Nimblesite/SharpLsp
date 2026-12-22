// A solution's VSTest passes share ONE stdout and write to it unsynchronised,
// so a `Test run for <dll> (<framework>)` banner can arrive glued to another
// pass's text on either side. A real six-project listing printed
// `The following Tests are available:The following Tests are available:…` on
// one line. A banner glued AFTER other text was never read, and its whole
// project left the Test Explorer without a word (Linux CI, #529: five of six
// framework fixtures). One glued BEFORE other text lost its framework, which is
// how a multi-targeted project lost a build (#532).
// Implements [TEST-DISCOVERY-FQN] and [NETFX-TEST-DISCOVERY].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import {
  parseAnnouncedAssemblies,
  parseAnnouncedFrameworks,
  parseTestAssemblies,
  parseTestList,
} from '../../test-discovery.js';
import { removeDirRecursive } from '../../utils';

const NET10 = '(.NETCoreApp,Version=v10.0)';
const NET8 = '(.NETCoreApp,Version=v8.0)';
const NET48 = '(.NETFramework,Version=v4.8)';
const NET47 = '(.NETFramework,Version=v4.7)';
const HEADER = 'The following Tests are available:';

suite('Test Explorer — banners glued by parallel VSTest passes [TEST-DISCOVERY-FQN]', () => {
  let root = '';
  const dll = (name: string): string => path.join(root, name, 'bin', 'Debug', `${name}.dll`);

  suiteSetup(() => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), 'sharplsp-glued-'));
    for (const name of ['A', 'B', 'C', 'D', 'E', 'My (copy) F']) {
      fs.mkdirSync(path.dirname(dll(name)), { recursive: true });
      fs.writeFileSync(dll(name), '');
    }
  });

  suiteTeardown(() => {
    removeDirRecursive(root);
  });

  test('every banner is announced, whatever another pass glued to either side of it', () => {
    const listing = [
      `Test run for ${dll('A')} ${NET10}`,
      `${HEADER}Test run for ${dll('B')} ${NET10}`,
      `Test run for ${dll('C')} ${NET48}Test run for ${dll('D')} ${NET8}`,
      `Test run for ${dll('E')} ${NET47}${HEADER}${HEADER}`,
      HEADER,
      '    A.UnitTest1.Test1',
    ].join('\n');
    const all = ['A', 'B', 'C', 'D', 'E'].map(dll);
    assert.deepStrictEqual(parseAnnouncedAssemblies(listing), all, 'all five, in banner order');
    assert.deepStrictEqual(parseTestAssemblies(listing), all, 'and all five are on disk');
    assert.deepStrictEqual(
      Object.fromEntries(parseAnnouncedFrameworks(listing)),
      {
        [dll('A')]: 'net10.0',
        [dll('B')]: 'net10.0',
        [dll('C')]: 'net48',
        [dll('D')]: 'net8.0',
        [dll('E')]: 'net47',
      },
      'each keeps the framework its own banner named, glue or no glue',
    );
  });

  test('a path with spaces and parentheses survives glue, and a parenthesised name after it does not move it', () => {
    const banner = `Test run for ${dll('My (copy) F')} ${NET10}`;
    const listing = `${HEADER}${banner}    Ns.Calc.Adds_Case (2)\r\n`;
    assert.deepStrictEqual(parseAnnouncedAssemblies(listing), [dll('My (copy) F')]);
    assert.deepStrictEqual(parseTestAssemblies(listing), [dll('My (copy) F')], 'it resolves');
    assert.strictEqual(
      parseAnnouncedFrameworks(listing).get(dll('My (copy) F')),
      'net10.0',
      'the framework is the group that names one, not the last parenthesis on the line',
    );
  });

  test('a test name carrying the words is not a banner, and a bare banner still is', () => {
    const named = `    Fs.Tests.Test run for widgets (fast)\n${HEADER}Test run for nothing`;
    assert.deepStrictEqual(parseAnnouncedAssemblies(named), [], 'no framework closes either one');
    assert.strictEqual(parseAnnouncedFrameworks(named).size, 0, 'and neither names a framework');
    const bare = `Test run for ${dll('A')}`;
    assert.deepStrictEqual(
      parseAnnouncedAssemblies(bare),
      [dll('A')],
      'a line it opens is a banner',
    );
    assert.strictEqual(parseAnnouncedFrameworks(bare).size, 0, 'one that names no framework');
  });

  // Windows CI, PR #718: two passes listing at once printed
  // `    Cs.….Fails_OnPurpose    Fs.….fails on purpose` on ONE line. Read
  // whole it was a single test nobody wrote, and a name glued to a theory row
  // vanished with it.
  test('every name is listed, whatever another pass glued to either side of it', () => {
    const banner = (name: string): string => `Test run for ${dll(name)} ${NET10}`;
    const glued: readonly (readonly [string, readonly string[]])[] = [
      ['    A.T.One    B.T.Two', ['A.T.One', 'B.T.Two']],
      ['    A.T.Three    B.T.Theory(a: 1, b: 2)', ['A.T.Three']],
      ['    B.T.Theory(a: 1)    A.T.Four', ['A.T.Four']],
      [`    A.T.Five${HEADER}`, ['A.T.Five']],
      [`${HEADER}    B.T.Six`, ['B.T.Six']],
      [`${HEADER}${HEADER}    B.T.Six2    A.T.Six3`, ['B.T.Six2', 'A.T.Six3']],
      [`    A.T.Seven${banner('B')}`, ['A.T.Seven']],
      [`${banner('A')}    B.T.Eight`, ['B.T.Eight']],
      [
        '    Fs.T.adds two numbers with spaces    A.T.Nine',
        ['Fs.T.adds two numbers with spaces', 'A.T.Nine'],
      ],
      ['    A.T.Ten    B.T.Adds_Case(2,2,4)', ['A.T.Ten', 'B.T.Adds_Case(2,2,4)']],
      [
        `    A.T.Eleven${banner('B')}${banner('C')}${HEADER}    B.T.Twelve`,
        ['A.T.Eleven', 'B.T.Twelve'],
      ],
      [
        '    A.T.Thirteen    B.T.Fourteen    C.T.Fifteen\r',
        ['A.T.Thirteen', 'B.T.Fourteen', 'C.T.Fifteen'],
      ],
      ['    A.T.Sixteen    A.T.Sixteen', ['A.T.Sixteen']],
    ];
    for (const [line, names] of glued) {
      assert.deepStrictEqual(parseTestList(line), names, `alone: ${JSON.stringify(line)}`);
      assert.deepStrictEqual(parseTestList(`${line}\r\n`), names, `CRLF: ${JSON.stringify(line)}`);
      assert.ok(
        parseTestList(line).every((name) => !name.includes('    ') && !name.includes(HEADER)),
        `no name keeps the glue: ${JSON.stringify(line)}`,
      );
    }
    const listing = glued.map(([line]) => line).join('\n');
    const all = [...new Set(glued.flatMap(([, names]) => names))];
    assert.deepStrictEqual(parseTestList(listing), all, 'the whole listing, in the order written');
    assert.strictEqual(parseTestList(listing).length, 20, 'twenty names, none invented or lost');
    assert.deepStrictEqual(
      parseAnnouncedAssemblies(listing),
      ['B', 'A', 'C'].map(dll),
      'and every banner glued among them is still announced',
    );
  });

  test('a test case keeps the indent-wide spaces inside its own arguments', () => {
    const spaced: readonly (readonly [string, readonly string[]])[] = [
      ['    A.T.Pads("a    b")', ['A.T.Pads("a    b")']],
      ['    A.T.Pads("a    b        c",2)', ['A.T.Pads("a    b        c",2)']],
      ['    A.T.Pads("    ")\r', ['A.T.Pads("    ")']],
      [
        '    A.T.One    B.T.Pads("a    b")    C.T.Two',
        ['A.T.One', 'B.T.Pads("a    b")', 'C.T.Two'],
      ],
      [`    B.T.Pads("a    b")${HEADER}    C.T.Three`, ['B.T.Pads("a    b")', 'C.T.Three']],
    ];
    for (const [line, names] of spaced) {
      assert.deepStrictEqual(parseTestList(line), names, `alone: ${JSON.stringify(line)}`);
    }
    const listing = spaced.map(([line]) => line).join('\n');
    const all = [...new Set(spaced.flatMap(([, names]) => names))];
    assert.deepStrictEqual(parseTestList(listing), all, 'together, in the order written');
    assert.deepStrictEqual(
      parseTestList('    A.T.Unclosed("a    B.T.Two'),
      [],
      'an argument list nothing closes names no test',
    );
  });

  test('a name carrying the words keeps them, and chatter is never taken apart into names', () => {
    const worded = '    Fs.Tests.Test run for widgets';
    assert.deepStrictEqual(parseTestList(worded), ['Fs.Tests.Test run for widgets'], 'kept whole');
    assert.deepStrictEqual(
      parseTestList(`${worded}Test run for ${dll('A')} ${NET10}`),
      ['Fs.Tests.Test run for widgets'],
      'only the banner its framework closes is cut off',
    );
    assert.deepStrictEqual(
      parseTestList(`${worded}    B.T.One${HEADER}`),
      ['Fs.Tests.Test run for widgets', 'B.T.One'],
      'and a name glued after it is still its own name',
    );
    const chatter = [
      '  -?, -h, --help    Show command line help.',
      "X.csproj : warning NU1903: Package 'X' has a known vulnerability    Foo.Bar",
      '[xUnit.net 00:00:00.12]     Discovered.Tests',
      '       at System.Reflection.MethodBaseInvoker.InvokeWithNoArgs(Object obj)',
      `Test run for ${dll('A')} ${NET10}`,
      HEADER,
    ];
    for (const line of chatter) {
      assert.deepStrictEqual(parseTestList(line), [], `${JSON.stringify(line)} lists nothing`);
    }
    assert.deepStrictEqual(parseTestList(chatter.join('\r\n')), [], 'nor do they together');
    assert.deepStrictEqual(
      parseTestList([...chatter, '    A.T.One    B.T.Two'].join('\n')),
      ['A.T.One', 'B.T.Two'],
      'while the names listed after them are read',
    );
  });
});
