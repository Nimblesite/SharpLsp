/**
 * Classifying one line of `dotnet test --list-tests` STDOUT.
 *
 * This is the fallback listing: the primary discovery path reads the
 * fully-qualified names VSTest writes to a file ([TEST-DISCOVERY-FQN]), and
 * this one salvages a run whose file never arrived. Every line is classified
 * INDEPENDENTLY — a banner-index slice is not admissible, because parallel
 * project builds interleave two projects' banners and names — and so is every
 * piece of a line two passes wrote at once.
 *
 * It lives apart from `test-discovery.ts` because it is pure: no process, no
 * filesystem, no VS Code. Implements the listing half of [TEST-DISCOVERY-FQN].
 */

import { dedupeLines } from './test-names.js';

/** VSTest prints one of these per test assembly it was handed. */
export const ASSEMBLY_BANNER = 'Test run for ';

/** Every FrameworkName a banner closes with carries this: `.NETCoreApp,Version=v10.0`. */
export const FRAMEWORK_VERSION = ',Version=';

/** VSTest opens each assembly's names with this line. */
const LISTING_HEADER = 'The following Tests are available:';

/** VSTest indents every name it lists by this. */
const NAME_INDENT = '    ';

/** What a line written by the listing itself, not by the build, starts with. */
const LISTING_OPENERS = [NAME_INDENT, LISTING_HEADER, ASSEMBLY_BANNER] as const;

/** Lower-cased prefixes of VSTest/MSBuild output lines that are never tests. */
const NOISE_PREFIXES = [
  'the following',
  'test run for',
  'no test',
  'starting test',
  'a total of',
  'passed!',
  'failed!',
  'skipped!',
  'microsoft',
  'copyright',
  'vstest',
  'determining',
  'restored',
  'restore complete',
  'build succeeded',
  'build started',
] as const;

/** Punctuation a display name never contains but a diagnostic or stack frame does. */
const NON_NAME_CHARACTERS = ['\\', '/', ':', '(', ')', ',', '"', "'", '<', '>', '='] as const;

/**
 * Punctuation that disqualifies a trailing `(...)` from being a test-case
 * argument list.
 *
 * An NUnit `[TestCase(2,2,4)]` prints `…Adds_Case(2,2,4)`: bare values and
 * commas, nothing else. A colon means NAMED arguments — a display name
 * (`Ns.Class.Param(x: 1)`), not the fully-qualified one — and a path separator,
 * scope marker or nested parenthesis means the line is a diagnostic that merely
 * happens to end in `)`.
 */
const NON_ARGUMENT_CHARACTERS = ['\\', '/', ':', '(', ')', '<', '>', '='] as const;

/** A managed stack frame starts with this, and is otherwise dotted-identifier shaped. */
const STACK_FRAME_PREFIX = 'at ';

/**
 * True when `line` is a discovered test's name. Names are dotted identifiers
 * (F# allows embedded spaces) optionally carrying a test-case argument list,
 * and never contain path or scope punctuation — so path lines, the
 * `Proj -> out.dll` mapping, version banners, the summary and, critically,
 * managed STACK FRAMES like
 * `at System.Reflection.MethodBaseInvoker.InvokeWithNoArgs(Object obj, …)` are
 * all excluded. A stack frame slipping through would make a crashed
 * `dotnet test` look like a successful enumeration to `salvageable`.
 */
export function isDiscoveredTestLine(line: string): boolean {
  if (line.includes(' -> ')) return false;
  const name = withoutCaseArguments(line.trim());
  if (name === undefined) return false;
  if (!name.includes('.')) return false;
  if (NON_NAME_CHARACTERS.some((character) => name.includes(character))) return false;
  const lower = name.toLowerCase();
  if (lower.startsWith(STACK_FRAME_PREFIX)) return false;
  return !NOISE_PREFIXES.some((prefix) => lower.startsWith(prefix));
}

/**
 * `line` with a trailing test-case argument list removed, or `undefined` when
 * what is inside the parentheses is not one.
 *
 * [TEST-DISCOVERY-FQN]'s table requires
 * `Cs.Nunit.Fixtures.CalculatorTests.Adds_Case(2,2,4)` to round-trip: an NUnit
 * `[TestCase]` and an MSTest `[DataRow]` carry their arguments INSIDE the
 * fully-qualified name. Rejecting every line containing a parenthesis or a
 * comma — which is how the shape used to be excluded — dropped every one of
 * them from the fallback listing, so a solution whose fully-qualified pass had
 * failed lost its entire NUnit and MSTest surface instead of degrading to it.
 */
function withoutCaseArguments(line: string): string | undefined {
  if (!line.endsWith(')')) return line;
  const open = line.indexOf('(');
  if (open <= 0) return undefined;
  const args = line.slice(open + 1, -1);
  const admissible = !NON_ARGUMENT_CHARACTERS.some((character) => args.includes(character));
  return admissible ? line.slice(0, open) : undefined;
}

/**
 * `piece` without the banners another pass glued after it. One glued after
 * other text counts only when its framework closes it — the banner rule of
 * [TEST-DISCOVERY-FQN] — so a name that carries the words keeps them.
 */
function withoutGluedBanners(piece: string): string {
  const banner = piece.lastIndexOf(ASSEMBLY_BANNER);
  return banner > 0 && piece.includes(FRAMEWORK_VERSION, banner)
    ? withoutGluedBanners(piece.slice(0, banner))
    : piece;
}

/**
 * Adds `piece` to the pieces before it. A test case's own arguments may hold
 * the indent (`Pads("a    b")`), so a piece whose list is still open takes the
 * next one back.
 */
function rejoinArguments(pieces: string[], piece: string): string[] {
  const last = pieces.at(-1);
  return last !== undefined && last.includes('(') && !last.endsWith(')')
    ? [...pieces.slice(0, -1), `${last}${NAME_INDENT}${piece}`]
    : [...pieces, piece];
}

/**
 * What each pass wrote on one stdout line.
 *
 * A solution's VSTest passes share ONE stdout and write to it unsynchronised,
 * so a name can arrive glued to another pass's name, header or banner: a
 * Windows listing printed `    Cs.….Fails_OnPurpose    Fs.….fails on purpose`
 * on one line, which read whole is a single test nobody wrote. Only a line the
 * listing itself opens is taken apart; build chatter stays whole, so no part
 * of a diagnostic or a help line is ever promoted to a name.
 */
function listedPieces(raw: string): string[] {
  const line = raw.trimEnd();
  return LISTING_OPENERS.some((opener) => line.startsWith(opener))
    ? line
        .split(LISTING_HEADER)
        .flatMap((part) => part.split(NAME_INDENT).reduce<string[]>(rejoinArguments, []))
        .map(withoutGluedBanners)
    : [line];
}

/** `output` as its passes would have written it in turn: each piece on a line of its own. */
function unglued(output: string): string {
  return output.split('\n').flatMap(listedPieces).join('\n');
}

/** Parse `dotnet test --list-tests` output into a de-duplicated list of names. */
export function parseTestList(output: string): string[] {
  return dedupeLines(unglued(output), isDiscoveredTestLine);
}

/**
 * The `<origin>: <severity> <code>:` separator MSBuild guarantees on every
 * diagnostic it prints, whatever the tool that raised it.
 */
const ERROR_MARKER = ': error ';
const BARE_WARNING_MARKER = ': warning :';

/**
 * True when `line` is a diagnostic that means the TARGET was refused.
 *
 * An MSBuild ERROR always is: nothing enumerated because something failed.
 *
 * A WARNING only is when it carries no diagnostic CODE. That is the line
 * separating the two cases this classifier exists to tell apart, and both are
 * real:
 *
 *   Core.csproj : warning NU1903: Package 'X' has a known vulnerability [s.slnx]
 *       A project that WAS restored and built, and simply holds no test. The
 *       solution is healthy; the empty tree is the truth.
 *
 *   NuGet.targets(198,5): warning : Unable to find a project to restore! [s.sln]
 *       No project was restored AT ALL. Not a report about a project — the
 *       build system saying it did nothing.
 *
 * A coded warning is ABOUT something MSBuild processed. A bare one comes from
 * the SDK's own targets and is structural. Treating every warning as a refusal
 * turned a library solution carrying an ordinary NU1903 advisory into a "Test
 * discovery failed" row, which is the same defect as the blank tree with the
 * sign flipped: a scan that went RIGHT reported as one that went wrong.
 */
function isRefusal(line: string): boolean {
  return line.includes(ERROR_MARKER) || line.includes(BARE_WARNING_MARKER);
}

/**
 * The diagnostics in a listing's output that mean the target was refused,
 * de-duplicated and in order.
 *
 * `dotnet` does NOT always answer a target it cannot use with a non-zero exit.
 * A solution that names projects but declares no solution configuration
 * restores nothing, lists nothing and still exits 0, saying only the bare
 * warning above. Read as an enumeration that simply found no test, that blanks
 * the Testing view behind VS Code's own "No tests have been found in this
 * workspace yet", whose one offered remedy — install a test extension — cannot
 * help. [TEST-MTP-MODULES] forbids exactly this: "a scan that went wrong and
 * found nothing is NOT an empty answer".
 *
 * Only consulted when a listing produced NOTHING, so a diagnostic over a
 * solution that did enumerate never reaches the user as a failure.
 *
 * Matched on the separator rather than over the whole line: an origin carries a
 * Windows drive letter, and a message can contain anything at all.
 */
export function parseListingDiagnostics(output: string): string[] {
  const diagnostics = new Set<string>();
  for (const raw of output.split('\n')) {
    const line = raw.trim();
    if (isRefusal(line)) diagnostics.add(line);
  }
  return [...diagnostics];
}
