// The extension's state gate, proven against what it must refuse and must not
// ([SHARPLSP-ARCHITECTURE-STATE]).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { createRequire } from 'node:module';
import rule from '../../editors/vscode/eslint/no-module-state.mjs';

const EDITOR = new URL('../../editors/vscode/', import.meta.url);
const require = createRequire(new URL('package.json', EDITOR));
const { Linter } = require('eslint');
const { parser } = require('typescript-eslint');

/** The rule's complaints about `code`, as the extension's own lint run would raise them. */
function complaints(code, options = {}) {
  const messages = new Linter().verify(code, {
    files: ['**/*'],
    languageOptions: { parser },
    plugins: { sharplsp: { rules: { 'no-module-state': rule } } },
    rules: { 'sharplsp/no-module-state': ['error', options] },
  });
  assert.deepEqual(messages.filter((message) => message.fatal), [], `parses: ${code}`);
  return messages.map((message) => message.message);
}

test('every way a module can hold state is refused', () => {
  for (const code of [
    'let count = 0;',
    'var count = 0;',
    'export let current: string | undefined;',
    'const seen = new Set<string>();',
    'export const byId = new Map<string, number>();',
    'const weak = new WeakMap();',
    'export const sort = new Signal(0);',
    'const client = signal(0), open = new Signal(false);',
    'const emitter = new EventEmitter<void>();',
    'const app = new App();',
    'const rows = [];',
    'const rows: string[] = [];',
    'const rows: Array<string> = load();',
    'const lookup = { a: 1 };',
    'const lookup: Record<string, number> = {};',
    'const lookup: Map<string, number> = build();',
    'class Cache { static last = 0; }',
    'class Cache { static readonly entries = new Map(); }',
    'class Cache { private static readonly rows: string[] = []; }',
    'globalThis.shared ??= {};',
    'function set() { globalThis.shared.count = 1; }',
    'globalThis.count++;',
    'export {}; declare global { var shared: number; }',
  ]) {
    const found = complaints(code);
    assert.equal(found.length, 1, `${code} → ${JSON.stringify(found)}`);
    assert.match(found[0], /App|readonly/, 'the message says what to do instead');
  }
});

test('constants, locals and instance state pass', () => {
  for (const code of [
    "const NAME = 'sharplsp';",
    'const LIMIT = 4 * 1024;',
    'const owner = Symbol();',
    "const KINDS = ['a', 'b'] as const;",
    "const KINDS: readonly string[] = ['a'];",
    'const KINDS: ReadonlyArray<string> = [];',
    "const KNOWN: ReadonlySet<string> = new Set(['a']);",
    'const LABELS: ReadonlyMap<string, string> = new Map();',
    'const LABELS: Readonly<Record<string, string>> = {};',
    'const read = () => { let count = 0; const seen = new Set(); return seen.size + count; };',
    'function walk() { let depth = 0; const rows = []; return rows.length + depth; }',
    'class Panel { private count = 0; private readonly rows = new Map(); }',
    "class Panel { static readonly Type = 'panel'; }",
  ]) {
    assert.deepEqual(complaints(code), [], code);
  }
});

test('only the entry point may hold the root, and it holds nothing else', () => {
  assert.deepEqual(complaints('const root = new App();', { root: 'App' }), []);
  assert.equal(complaints('const cache = new Map();', { root: 'App' }).length, 1);
  assert.equal(complaints('let root = new App();', { root: 'App' }).length, 1);
  const config = readFileSync(new URL('eslint.config.mjs', EDITOR), 'utf8');
  assert.ok(config.includes("'sharplsp/no-module-state': 'error'"), 'every source file is gated');
  assert.equal(config.split("root: 'App'").length, 2, 'and one file alone is the entry point');
});
