// Every string the extension shows is translated for each locale it ships.
//
// VS Code falls back to the English text for a key a locale's file lacks, so a
// missing translation ships without a sound: eleven did, among them a command
// title and every debug-launch option. A translation also has to keep what the
// user must type or recognise exactly: the setting names, commands and flags
// the English text writes in backticks.

import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';

const EXTENSION_ROOT = path.resolve(__dirname, '../../..');
const LOCALES: readonly string[] = ['ja', 'zh-cn'];
const CODE_SPAN = /`[^`]+`/g;

function strings(file: string): Map<string, string> {
  const parsed: unknown = JSON.parse(fs.readFileSync(path.join(EXTENSION_ROOT, file), 'utf-8'));
  assert.ok(typeof parsed === 'object' && parsed !== null, `${file} holds an object`);
  const entries = Object.entries(parsed);
  for (const [key, value] of entries) {
    assert.equal(typeof value, 'string', `${file}: ${key} is a string`);
  }
  return new Map(entries.map(([key, value]) => [key, String(value)]));
}

/** Every `%key%` placeholder among the manifest's values, however deep. */
function placeholders(value: unknown): string[] {
  if (typeof value === 'string') {
    return value.length > 2 && value.startsWith('%') && value.endsWith('%')
      ? [value.slice(1, -1)]
      : [];
  }
  return typeof value === 'object' && value !== null
    ? Object.values(value).flatMap(placeholders)
    : [];
}

suite('Localization — every string is translated in every shipped locale', () => {
  const english = strings('package.nls.json');

  test('the manifest and the English strings name exactly the same keys', () => {
    const manifest: unknown = JSON.parse(
      fs.readFileSync(path.join(EXTENSION_ROOT, 'package.json'), 'utf-8'),
    );
    const used = new Set(placeholders(manifest));
    const undefinedKeys = [...used].filter((key) => !english.has(key));
    const unusedKeys = [...english.keys()].filter((key) => !used.has(key));

    assert.ok(used.size > 100, `the manifest names ${used.size} localized strings`);
    assert.deepEqual(undefinedKeys, [], 'the manifest names a key package.nls.json lacks');
    assert.deepEqual(unusedKeys, [], 'package.nls.json keeps a string the manifest never shows');
    for (const key of [
      'cmd.addFSharpSourceFile',
      'debugger.exceptionPolicy',
      'debugger.blazor.label',
    ]) {
      assert.ok(used.has(key), `the manifest shows ${key} through its translations`);
    }
  });

  for (const locale of LOCALES) {
    const file = `package.nls.${locale}.json`;

    test(`${locale}: translates exactly the English keys, in the English order`, () => {
      const translated = strings(file);
      const missing = [...english.keys()].filter((key) => !translated.has(key));
      const unknown = [...translated.keys()].filter((key) => !english.has(key));

      assert.ok(english.size > 50, `package.nls.json holds ${english.size} strings`);
      assert.deepEqual(missing, [], `${file} lacks a translation`);
      assert.deepEqual(unknown, [], `${file} translates a key the extension no longer has`);
      assert.deepEqual(
        [...translated.keys()],
        [...english.keys()],
        `${file} follows the English order`,
      );
      assert.equal(translated.size, english.size, `${file} has one translation per string`);
    });

    test(`${locale}: no translation is empty or drops what the user must type exactly`, () => {
      const translated = strings(file);
      const empty = [...translated].filter(([, text]) => text.trim() === '').map(([key]) => key);
      const dropped = [...english].flatMap(([key, text]) =>
        (text.match(CODE_SPAN) ?? [])
          .filter((span) => !(translated.get(key) ?? '').includes(span))
          .map((span) => `${key}: ${span}`),
      );
      const spans = [...english.values()].flatMap((text) => text.match(CODE_SPAN) ?? []);

      assert.deepEqual(empty, [], `${file} has an empty translation`);
      assert.ok(spans.length > 10, `the English strings hold ${spans.length} code spans`);
      assert.deepEqual(dropped, [], `${file} drops a setting name, command or flag`);
    });
  }
});
