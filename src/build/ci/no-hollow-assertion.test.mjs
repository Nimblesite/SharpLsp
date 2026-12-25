// The extension's hollow assertion gate, run against what it must refuse and must
// not ([VERIFY-PROOF-GUARD]).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { createRequire } from 'node:module';
import rule from '../../editors/vscode/eslint/no-hollow-assertion.mjs';

const EDITOR = new URL('../../editors/vscode/', import.meta.url);
const require = createRequire(new URL('package.json', EDITOR));
const { Linter } = require('eslint');
const { parser } = require('typescript-eslint');

/** The rule's complaints about `code`, as the extension's own lint run would raise them. */
function complaints(code) {
  const messages = new Linter().verify(code, {
    files: ['**/*'],
    languageOptions: { parser },
    plugins: { sharplsp: { rules: { 'no-hollow-assertion': rule } } },
    rules: { 'sharplsp/no-hollow-assertion': 'error' },
  });
  assert.deepEqual(messages.filter((message) => message.fatal), [], `parses: ${code}`);
  return messages.map((message) => message.message);
}

test('an assertion that no code can fail is refused', () => {
  for (const code of [
    'assert.ok(true);',
    "assert.ok(true, 'Server did not crash');",
    'assert(true);',
    'assert(1);',
    "assert.ok('reached');",
    'assert.ok(!false);',
    'assert.ok({});',
    'assert.equal(1, 1);',
    'assert.strictEqual(true, true);',
    "assert.deepStrictEqual(['a'], ['a']);",
    'assert.deepEqual({ a: [1] }, { a: [1] });',
    'assert.notStrictEqual(1, 2);',
    'assert.strictEqual(`a`, `a`);',
    'assert.strictEqual(-1, -1);',
    'const LIMIT = 5; assert.strictEqual(LIMIT, 5);',
    "const tabs = ['browse', 'installed']; assert.deepStrictEqual(tabs, ['browse', 'installed']);",
    "const commands = ['a', 'b']; assert.strictEqual(commands.length, 2);",
    "const commands = ['a'] as const; assert.strictEqual(commands[0], 'a');",
    'function check(count) { assert.strictEqual(count, count); }',
    'function check(panel) { assert.deepStrictEqual(panel.rows, panel.rows); }',
  ]) {
    const found = complaints(code);
    assert.equal(found.length, 1, `${code} → ${JSON.stringify(found)}`);
    assert.match(found[0], /cannot fail/, 'the message says what is wrong');
  }
});

test('an assertion about something the code computed passes', () => {
  for (const code of [
    'assert.ok(ready);',
    'assert.ok(rows.length > 0);',
    'assert.strictEqual(count(), 5);',
    'assert.strictEqual(render(1), render(1));',
    'const LIMIT = 5; assert.strictEqual(limit(), LIMIT);',
    'let seen = 0; run(() => { seen = 1; }); assert.strictEqual(seen, 1);',
    'const calls = []; run((call) => calls.push(call)); assert.strictEqual(calls.length, 1);',
    'const calls = []; run(calls); assert.deepStrictEqual(calls, []);',
    'const state = { open: true }; close(state); assert.strictEqual(state.open, false);',
    'const { length } = rows(); assert.strictEqual(length, 2);',
    "assert.fail('must not get here');",
    "assert.ok(false, 'must not get here');",
    "assert.rejects(run(), /refused/);",
    'other.ok(true);',
  ]) {
    assert.deepEqual(complaints(code), [], code);
  }
});

test('every extension test is gated', () => {
  const config = readFileSync(new URL('eslint.config.mjs', EDITOR), 'utf8');
  assert.ok(config.includes("'sharplsp/no-hollow-assertion': 'error'"), 'the rule is on');
});
