/**
 * `dotnet test --filter` expression building.
 *
 * A filter is an EXPRESSION, not a literal: `(`, `)`, `&`, `|`, `=`, `!`, `~`
 * and `\` are grammar, so a fully-qualified name containing any of them has to
 * be escaped before it is substituted in. This is not cosmetic — an NUnit
 * `[TestCase]` FQN is literally `Ns.Class.AddsCase(2,2,4)`, and handing that to
 * VSTest unescaped makes the NUnit adapter throw
 * (`VsTestFilter.get_IsEmpty()`), so the run dies instead of reporting a result.
 *
 * Implements [TEST-FILTER-ESCAPE].
 */

import { batchByWidth, MAX_ARG_CHARS } from './test-batching.js';

/** Characters VSTest's filter grammar reserves; each is escaped with a backslash. */
const FILTER_METACHARACTERS: ReadonlySet<string> = new Set([
  '\\',
  '(',
  ')',
  '&',
  '|',
  '=',
  '!',
  '~',
]);

/**
 * Escape a fully-qualified test name for use as a `--filter` value.
 *
 * A membership test over code points rather than a regex replace: the escape has
 * to cover the backslash itself, and a `String.replace` with a non-global regex
 * is the classic incomplete-sanitization bug.
 */
export function escapeFilterValue(fullyQualifiedName: string): string {
  let escaped = '';
  for (const char of fullyQualifiedName) {
    escaped += FILTER_METACHARACTERS.has(char) ? `\\${char}` : char;
  }
  return escaped;
}

/** `FullyQualifiedName=<escaped>` — the clause matching exactly one test. */
export function filterClause(fullyQualifiedName: string): string {
  return `FullyQualifiedName=${escapeFilterValue(fullyQualifiedName)}`;
}

/** OR the per-test clauses together; `|` is the grammar's union operator. */
export function filterExpression(fullyQualifiedNames: readonly string[]): string {
  return fullyQualifiedNames.map(filterClause).join('|');
}

/**
 * Ceiling on the joined `--filter` expression handed to ONE `dotnet test`.
 *
 * Windows caps a process command line at 32 767 characters, and past it
 * Node's `spawn` THROWS SYNCHRONOUSLY (issue: 816 discovered tests, ▶ on the
 * root of the Testing view, `spawn ENAMETOOLONG` rejected the run handler).
 */
export const MAX_FILTER_ARG_CHARS = MAX_ARG_CHARS;

/**
 * Split fully-qualified names into batches whose joined filter expression
 * stays under the Windows command-line ceiling.
 *
 * The cost of a name is its escaped clause plus the joining `|` — escaping can
 * GROW the text (every `(` gains a backslash), so the clause is measured, not
 * the raw name.
 */
export function filterBatches(
  fullyQualifiedNames: readonly string[],
  maxChars: number = MAX_FILTER_ARG_CHARS,
): string[][] {
  return batchByWidth(fullyQualifiedNames, (name) => filterClause(name).length + 1, maxChars);
}

/** Which command carries the selection: `dotnet test` passes it through MSBuild. */
export type SelectionCommand = 'test' | 'vstest';

/** Ceiling on the `NUnit.Where` argument; Windows allows 32 767 for the whole line. */
export const NUNIT_WHERE_MAX_CHARS = 30_000;

const REGEX_METACHARACTERS: ReadonlySet<string> = new Set('\\^\'"%;$.|?*+()[]{}');
/** Characters a class cannot hold, or NUnit, MSBuild or an SDK would read as its own. */
const HEX_IN_REGEX: ReadonlySet<string> = new Set('\\^\'"%;');
const MSBUILD_SPECIAL: ReadonlySet<string> = new Set('%;"\\');

/** Rewrite each character of `text` found in `special`, and keep the rest. */
function rewrite(text: string, special: ReadonlySet<string>, as: (char: string) => string): string {
  return Array.from(text, (char) => (special.has(char) ? as(char) : char)).join('');
}

const hexOf = (char: string): string => char.charCodeAt(0).toString(16).toUpperCase();

/** `char` as a regex literal; its backslash is doubled, as an NUnit string needs. */
const regexLiteral = (char: string): string =>
  HEX_IN_REGEX.has(char) ? `\\\\x${hexOf(char)}` : `[${char}]`;

/**
 * `argument` as `dotnet test` must receive it: the CLI hands it to MSBuild as a
 * property, where the `"` or `;` of `Ns.C.Adds("a;b")` ends the value and the
 * command dies before any test runs.
 */
export function msbuildArgument(argument: string): string {
  return rewrite(argument, MSBUILD_SPECIAL, (char) => `%${hexOf(char)}`);
}

/**
 * The arguments that select `names` in NUnit's OWN language, for the run after
 * its adapter refused `--filter`. They go LAST, after `--`. An anchored regex,
 * because adapter 6 matches no name with a space by `test ==`. Other adapters
 * ignore the setting and run everything, and so does a selection too wide for
 * one command line: none is returned.
 */
export function nunitSelectionArgs(names: readonly string[], command: SelectionCommand): string[] {
  if (names.length === 0) return [];
  const clauses = names.map(
    (name) => `test=~'^${rewrite(name, REGEX_METACHARACTERS, regexLiteral)}$'`,
  );
  const where = `NUnit.Where=${clauses.join('||')}`;
  const argument = command === 'test' ? msbuildArgument(where) : where;
  return argument.length > NUNIT_WHERE_MAX_CHARS ? [] : ['--', argument];
}
