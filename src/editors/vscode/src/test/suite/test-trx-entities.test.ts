// What a TRX report's character and entity references decode to.
//
// VSTest writes a report through `XmlWriter`, so everything a test printed or
// asserted reaches the file escaped: every CR as `&#xD;`, and `<`, `>`, `&` and
// quotes as the five XML entities. The Test Explorer shows that text to the
// user, so each reference must come back as the character it stands for, once
// and only once, wherever in the report it sits. Implements [TEST-RUN-TRX] and
// [TEST-RUN-OUTPUT] (#695).

import * as assert from 'node:assert/strict';
import { parseTrxReport } from '../../test-trx.js';
import type { TrxTestResult } from '../../test-trx.js';
import { FAST_MS } from './test-timeouts';

/** One failed generic test and one passing test that wrote lines, as VSTest escapes them. */
const ESCAPED_TRX = [
  '<?xml version="1.0" encoding="UTF-8"?>',
  '<TestRun xmlns="http://microsoft.com/schemas/VisualStudio/TeamTest/2010">',
  '  <Results>',
  '    <UnitTestResult testId="r1" testName="Roundtrips&lt;Int32&gt;" outcome="Failed" duration="00:00:00.0010000">',
  '      <Output>',
  '        <StdOut>first&#xD;&#xA;second&#13;&#10;third &#x1F600;</StdOut>',
  '        <StdErr>tab&#x9;here, literal &amp;#xD; and &amp;amp; stay text</StdErr>',
  '        <ErrorInfo>',
  '          <Message>Expected: &lt;a &amp; b&gt;&#xD;&#xA;Actual:   &quot;x&quot; &apos;y&apos;</Message>',
  '          <StackTrace>   at Ns.Box`1.Roundtrips[T]() in C:\\src\\A&amp;B\\Tests.cs:line 9&#xD;&#xA;   at Ns.Runner.Run()</StackTrace>',
  '        </ErrorInfo>',
  '      </Output>',
  '    </UnitTestResult>',
  '    <UnitTestResult testId="r2" testName="Writes" outcome="Passed" duration="00:00:00.0020000">',
  '      <Output><TextMessages>',
  '        <Message>x &lt; y &amp;&amp; y &gt; z</Message>',
  '        <Message>42</Message>',
  '        <Message>carriage&#xD;return</Message>',
  '      </TextMessages></Output>',
  '    </UnitTestResult>',
  '  </Results>',
  '  <TestDefinitions>',
  '    <UnitTest id="r1" name="Roundtrips&lt;Int32&gt;"><TestMethod className="Ns.Box&lt;Int32&gt;" name="Roundtrips" codeBase="/tmp/A&amp;B/Tests.dll" /></UnitTest>',
  '    <UnitTest id="r2" name="Writes"><TestMethod className="Ns.Writer" name="Writes" /></UnitTest>',
  '  </TestDefinitions>',
  '  <ResultSummary outcome="Failed"><RunInfos>',
  '    <RunInfo outcome="Warning"><Text>No test matches &quot;Name~A&amp;B&quot;&#xD;&#xA;in Tests.dll</Text></RunInfo>',
  '  </RunInfos></ResultSummary>',
  '</TestRun>',
].join('\n');

/** The result reported under `name`, which must exist. */
function resultNamed(results: readonly TrxTestResult[], name: string): TrxTestResult {
  const found = results.find((result) => result.fullyQualifiedName === name);
  assert.ok(found, `no result keyed ${name}: ${results.map((r) => r.fullyQualifiedName).join()}`);
  return found;
}

suite('Test Explorer — TRX character and entity references', () => {
  test('a failed test shows the characters VSTest escaped, in every field', function () {
    this.timeout(FAST_MS);
    const { results } = parseTrxReport(ESCAPED_TRX);
    assert.strictEqual(results.length, 2, 'both results are read');

    // Attributes decode too: the generic type's angle brackets key and label the row.
    const failed = resultNamed(results, 'Ns.Box<Int32>.Roundtrips');
    assert.strictEqual(failed.displayName, 'Roundtrips<Int32>', 'the label shows real brackets');
    assert.strictEqual(failed.outcome, 'failed');
    assert.strictEqual(failed.durationMs, 1);
    assert.deepStrictEqual(
      failed.sources?.map((source) => source.source),
      ['/tmp/A&B/Tests.dll'],
      'an ampersand in the assembly path is one ampersand',
    );

    // The assertion text: all five XML entities, and CR LF from hex references.
    assert.strictEqual(failed.message, 'Expected: <a & b>\r\nActual:   "x" \'y\'');
    assert.ok(!failed.message.includes('&'.concat('#')), 'no reference survives undecoded');
    assert.strictEqual(
      failed.stackTrace,
      'at Ns.Box`1.Roundtrips[T]() in C:\\src\\A&B\\Tests.cs:line 9\r\n   at Ns.Runner.Run()',
    );
    assert.strictEqual(
      failed.stackTrace.split('\r\n').length,
      2,
      'two frames, split on a real CR LF',
    );

    // What it printed: hex and decimal references, an astral code point, a tab,
    // and escaped ampersands decoded exactly ONCE - `&amp;#xD;` is the text `&#xD;`.
    assert.strictEqual(
      failed.output,
      'first\r\nsecond\r\nthird \u{1F600}\ntab\there, literal &#xD; and &amp; stay text',
    );
    assert.strictEqual(failed.output.split('\r').length, 3, 'exactly two carriage returns');
    assert.ok(!failed.output.includes('&amp;amp;'), 'nothing is left double-escaped');
  });

  test('written lines and run messages decode without turning text into values', function () {
    this.timeout(FAST_MS);
    const { results, runInfos } = parseTrxReport(ESCAPED_TRX);

    // One `<Message>` per written line: operators come back, `42` stays a line of text.
    const passed = resultNamed(results, 'Ns.Writer.Writes');
    assert.strictEqual(passed.outcome, 'passed');
    assert.strictEqual(passed.message, undefined, 'a pass carries no assertion text');
    assert.strictEqual(passed.output, 'x < y && y > z\n42\ncarriage\rreturn');
    assert.deepStrictEqual(passed.output.split('\n'), ['x < y && y > z', '42', 'carriage\rreturn']);

    // The run-level message decodes the same way as a test's own text.
    assert.strictEqual(runInfos.length, 1);
    assert.strictEqual(runInfos[0]?.outcome, 'Warning');
    assert.strictEqual(runInfos[0]?.text, 'No test matches "Name~A&B"\r\nin Tests.dll');

    // Parsing is repeatable: a second read of the same report is identical, so
    // no decoder state leaks from one report into the next.
    assert.deepStrictEqual(parseTrxReport(ESCAPED_TRX), { results, runInfos });
    assert.deepStrictEqual(
      parseTrxReport(
        '<TestRun><ResultSummary><RunInfos><RunInfo outcome="Error"><Text>a&#xD;b</Text></RunInfo></RunInfos></ResultSummary></TestRun>',
      ).runInfos,
      [{ outcome: 'Error', text: 'a\rb' }],
      'a later, smaller report decodes on its own',
    );
    // Surrogate and out-of-range numeric references are invalid Unicode scalars and stay undecoded.
    assert.deepStrictEqual(
      parseTrxReport(
        '<TestRun><ResultSummary><RunInfos><RunInfo outcome="Error"><Text>&#xD800;&#57343;&#0;&#x110000;</Text></RunInfo></RunInfos></ResultSummary></TestRun>',
      ).runInfos,
      [{ outcome: 'Error', text: '&#xD800;&#57343;&#0;&#x110000;' }],
      'surrogate and out-of-range character references stay undecoded',
    );
  });
});
