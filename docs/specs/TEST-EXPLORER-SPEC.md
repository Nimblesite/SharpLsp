# Test Explorer Specification `[TEST-EXPLORER]`

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, is caked in assertions and input permutations and formally verified. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

## Overview `[TEST-OVERVIEW]`

The Test Explorer is the VS Code Testing-API surface for .NET test projects. It discovers
every test in the loaded solution (or, absent one, in each eligible workspace folder), runs and
debugs them, and collects coverage. Discovery and execution shell out to the `dotnet`
CLI; workspace symbols supply source locations and owning-project metadata for selected
builds. No proprietary test host is required.

It supports xUnit, NUnit, MSTest, Expecto and FsCheck, in **both C# and F#**. F# is not a
second-class case here: idiomatic F# backtick bindings produce fully-qualified names that
contain spaces, and an F# `[<TestClass>]` nested in a module produces a CLR nested-type name
containing `+`. Both must survive discovery, filtering and result attribution verbatim.

There are TWO runners, and the Test Explorer supports both. VSTest is the older one.
Microsoft.Testing.Platform (MTP) is the newer one, and it is the default for `xunit.v3`
4.0.0 and later. The two paths share the tree, the TRX reader and every report step; they
differ only in the commands that discover and run the tests ([TEST-MTP-DETECT]).

```mermaid
flowchart LR
    VIEW["VS Code Testing view"] --> CONTROLLER["SharpLspTestController<br/>testing.ts"]
    CONTROLLER --> DISCOVERY["discovery — listTests()<br/>test-discovery.ts"]
    CONTROLLER --> EXECUTION["execution — runTests()<br/>test-execution.ts"]
    CONTROLLER --> COVERAGE["coverage — Cobertura<br/>test-coverage.ts"]
    DISCOVERY --> LISTTESTS["dotnet test --list-tests<br/>builds; announces assemblies"]
    DISCOVERY --> VSTEST["dotnet vstest<br/>--ListFullyQualifiedTests"]
    DISCOVERY --> MTPLIST["dotnet exec module.dll<br/>--list-tests json / -list full/json"]
    EXECUTION --> RUN["dotnet test<br/>--filter … --logger trx"]
    EXECUTION --> MTPRUN["dotnet exec module.dll<br/>--filter-uid / -id … --report-trx / -result-trx"]
    RUN --> TRX["TRX report<br/>→ per-test outcome<br/>test-trx.ts"]
    MTPRUN --> TRX
```

## Test build configuration `[TEST-BUILD-CONFIGURATION]`

Test discovery, Run, Coverage, per-framework Run and Debug explicitly select the
shared `[testing].configuration` setting ([CONFIG-TESTING]), defaulting to `Debug`.
This overrides a project's own Release default. Resolve settings for each new
operation; changing the setting must change both the build and output evaluation.
VSTest and MTP must execute assemblies from that same configuration. Never guess
output paths or reuse the previous configuration's assembly after a setting change.
Real C# and F# tests must prove which assembly executed through conditional code,
and debugger tests must prove user breakpoints bind and locals are inspectable.

## Incremental test builds `[TEST-BUILD-GRAPH]`

Every run, coverage or debug gesture ensures the selected tests' owning projects
and transitive project references are up to date before execution. Use ordinary
incremental MSBuild targets; never clean or force Rebuild for a run. Preserve project
ownership from real workspace/discovery metadata rather than deriving project paths
from assembly filenames. A selection must not build unrelated test projects. When
ownership is unavailable, retain the original safe discovery target instead of
guessing or silently omitting a dependency.

Unchanged assemblies retain their build timestamps. Editing a referenced library
must change the selected test's behavior on the next run. A compilation failure
must report a build error and execute no stale output for that project; repairing
the project must allow the next run. Framework-specific runs and MTP modules
resolve their current configured outputs after building, preserving test filters
and reporting only the selected results. Cancellation must prevent subsequent
projects from starting.

The Testing view must preserve compiler/MSBuild diagnostics for a failed build,
including the source file, diagnostic code and message when available, rather
than reporting only the process exit code. Coverage gestures clear previous
reports before building; a failed build must not publish stale coverage.

## Discovery by Fully-Qualified Name `[TEST-DISCOVERY-FQN]`

A test item's id MUST be the VSTest `TestCase.FullyQualifiedName`, because that is the only
value `dotnet test --filter FullyQualifiedName=` accepts. Discovery therefore runs in two
passes:

1. `dotnet test <target> --list-tests --nologo --verbosity quiet` — used to BUILD the
   projects and to learn, from the `Test run for <assembly> (<framework>)` banners, which
   test assemblies were produced. A solution prints one banner per project, and the banners
   and names of parallel projects interleave arbitrarily, so every line is classified
   independently; a banner-index slice is not admissible. The passes also write to one
   stdout unsynchronised, so a banner can arrive glued to another pass's text on either
   side of it (`The following Tests are available:Test run for …`). Every banner on a line
   counts, wherever it starts. One that does not open its line counts only when its
   `(<FrameworkName>)` closes it, so a test name carrying the words is never a banner. The
   framework is the rightmost group naming one, never simply the last parenthesis. Names
   glue the same way (`    A.Tests.One    B.Tests.Two` on one line), so a line the listing
   itself opens — with the name indent, the header or a banner — is read as the pieces each
   pass wrote: split at every header and name indent, a framework-closed banner cut off the
   end. An indent inside a test case's open argument list (`Pads("a    b")`) is the argument's
   own and splits nothing. Build chatter is never taken apart.
2. `dotnet vstest <assembly…> --ListFullyQualifiedTests --ListTestsTargetPath:<file>` —
   writes `TestCase.FullyQualifiedName` verbatim, one per line, to a file. The FILE is the
   source of truth: a non-zero exit with a populated file still counts.

The listing from pass 1 prints each test's **DisplayName**, not its FullyQualifiedName.
xUnit's DisplayName happens to equal `Namespace.Class.Method`, so scraping the listing
worked for xUnit by accident; NUnit and MSTest default their DisplayName to the BARE method
name, so those tests were dropped outright and could never have been run by FQN filter
(issue #180). The DisplayName listing survives only as a last-resort fallback for a project
that neither runner could enumerate. A Microsoft.Testing.Platform project is NOT that case:
it has its own discovery path ([TEST-MTP-DISCOVERY]).

Name shapes that MUST round-trip unchanged:

| Framework / language | Fully-qualified name |
|---|---|
| xUnit, C# | `Cs.Xunit.Fixtures.CalculatorTests.Adds_TwoNumbers` |
| xUnit `[Theory]`, C# | `Cs.Xunit.Fixtures.CalculatorTests.Adds_Theory` (no row data) |
| xUnit, F# backtick | `Fs.Xunit.Fixtures.adds two numbers with spaces` (SPACES) |
| NUnit `[TestCase]`, C# | `Cs.Nunit.Fixtures.CalculatorTests.Adds_Case(2,2,4)` (PARENTHESES) |
| MSTest `[DataRow]`, C# | `Cs.Mstest.Fixtures.CalculatorTests.Adds_Row` (no row data) |
| MSTest, F# | `Fs.Mstest.Fixtures+CalculatorTests.AddsTwoNumbers` (nested-type `+`) |

An adapter may DECORATE the name it reports. `xunit.runner.visualstudio` 2.2.0 — still
pinned by real-world projects — reports
`Ns.Class.Method (d87517d9ff18440615ea8de9ec508cb292e09385)`, appending the test case's
`UniqueID` (a SHA-1, 40 hex digits) after a SPACE. That decoration MUST be stripped before the
name becomes an id: kept, it labels the test with a hex blob, makes
`--filter FullyQualifiedName=` escape the parentheses and match nothing, and cannot be
reconciled with the TRX report, which keys on the bare `className.name` — so every test in
the project errors with "No result reported". Each row of a theory carries its own unique ID,
so stripping also collapses them onto the one name they share, as the table below requires.

Stripping MUST NOT touch a name that legitimately ends in parentheses: the NUnit `[TestCase]`
shape `Ns.Class.Adds_Case(2,2,4)` has no space before the `(` and no hex inside it, and both
conditions are what distinguish the two.

The assembly path in that banner comes through MSBuild, which reserves `%`, `*`, `?`, `@`,
`$`, `(`, `)`, `;`, `'` and `,` and encodes them as `%XX`. A solution under
`C:\Program Files (x86)\…` — the commonest Windows path with a reserved character — is
therefore announced as `C:\Program Files %28x86%29\…`, which does not exist. That path MUST be
decoded before the existence check: dropping it skips the fully-qualified pass entirely and
degrades discovery to DisplayName scraping, which silently loses every NUnit test, every MSTest
test and every theory. The raw banner text is preserved; the decode happens when resolving it
to a file.

Discovery MUST NOT throw. `listTests` resolves a `TestListing` carrying the names, an `ok`
flag saying whether the enumeration ran to completion, and warnings for the log. A sweep in
which NO target could be enumerated leaves the previously discovered tree standing rather
than blanking the Testing view on a transient `dotnet` failure.

A KILLED `dotnet` process (timeout or signal) is always fatal to a sweep: its stdout is
truncated at an arbitrary point, so a partial listing must never be treated as complete. A
non-zero EXIT is tolerated when the output still carried a parseable listing — a sibling
project failing to build must not hide the tests that did enumerate. The failure itself still
reaches the log as a warning carrying the run's error lines: the tests the run never reached
must not vanish without a word.

Assemblies are handed to `dotnet vstest` in batches whose joined argument text stays under
the Windows 32 767-character command-line ceiling; a solution with dozens of test projects
otherwise fails to spawn instead of enumerating.

A MULTI-TARGETED test project announces one banner per target framework, so
`<TargetFrameworks>net8.0;net9.0</TargetFrameworks>` reports two assemblies sharing a file
name under different `bin/<config>/<tfm>/` directories. They are ONE project and MUST
collapse to one assembly group: left apart, every namespace, class and test of that project
renders TWICE under two labels the user cannot tell apart. The collapsed group's names are
the UNION of the frameworks' listings, never the first framework's alone — a test compiled
behind `#if NET8_0` exists in only one assembly, and dropping it would trade a duplicated
tree for a missing test.

## Go to Test `[TEST-GOTO-SOURCE]`

The Testing view's built-in **Go to Test** action (`testing.editFocusedTest`) reveals a test
item at `TestItem.uri` and `TestItem.range`. It is menu-gated on `testItemHasUri`, so an item
with no URI does not even offer the action, and an item whose URI is a DIRECTORY opens
nothing at all — the user right-clicks a test, picks Go to Test, and the editor does not move.

Every TEST leaf MUST therefore carry:

- `uri` — the **source file that declares the test**, never the project directory, the
  solution directory or the built assembly. `vscode.workspace.openTextDocument(uri)` must
  succeed on it.
- `range` — the declaration of the test itself, so the reveal lands on the method/binding and
  not on line 1 of a file that happens to hold a hundred tests.

This holds for **F# first**: an idiomatic `let \`\`adds two numbers\`\` ()` binding in a module
must resolve to its own line in the `.fs` file exactly as a C# `[Fact]` method resolves to its
line in the `.cs` file. Locations come from the AST/CST of the declaring document — never
from string or regex matching over source text.

Group nodes (Assembly → Namespace → Class) carry the same contract where a single declaring
file exists for them; an assembly root has no source file and keeps the project directory.

A runner's own location wins (MTP reports one for every framework except NUnit). Every test it
does not locate, including every VSTest test, is found via the discovery target's lightweight
`sharplsp/workspaceSymbols` project listing (`lazy: true`, [SE-WORKSPACE-SYMBOLS-REQUEST])
followed by `sharplsp/projectSymbols` **only for the test projects that own discovered tests**
— never requesting or indexing symbols for non-test library projects on large solutions. Each
symbol is matched by the name .NET reports: a member joins its container with
`.`, and a type or F# module nested in a type or module joins with `+` (`Ns.Outer+Inner.M`; an F#
module compiles to a static class). F# declarations are re-rooted under the file's root namespace
or module by range. The reveal lands on the symbol's `selectionRange`, and a data-row id
(`M(a: 1)`) is declared as its method `M` (`test-source-locations.ts`). Discovery re-runs when the
server comes (back) up, so a sweep that ran before it did gains its locations.

## Filter Grammar `[TEST-FILTER-ESCAPE]`

`--filter` takes an EXPRESSION, not a literal. `\`, `(`, `)`, `&`, `|`, `=`, `!` and `~` are
grammar and MUST be backslash-escaped inside a fully-qualified name before substitution. An
unescaped NUnit `[TestCase]` name crashes the NUnit adapter
(`VsTestFilter.get_IsEmpty()`), so the run dies instead of reporting a result. Multiple
selected tests are OR'd with an UNESCAPED `|` between escaped clauses.

`dotnet test` hands the expression to MSBuild as a property, where a `"` or `;` ends the value
and the command dies before any test runs (`Adds("a;b")`, an ordinary NUnit case). `%`, `;`, `"`
and `\` MUST therefore also be MSBuild-escaped for `dotnet test`, and MUST NOT be for
`dotnet vstest`, which has no MSBuild in between.

Escaping is necessary but not sufficient. An adapter may REFUSE a syntactically valid
filter: NUnit's own filter parser rejects any fully-qualified name containing a SPACE
(`Unexpected Word 'on' at position 43 in selection expression`), which is every idiomatic F#
backtick test in an NUnit project. TRX records that refusal structurally, as a run-level
`RunInfo` with `outcome="Error"` — distinct from the `outcome="Warning"` VSTest writes for
"No test matches the given testcase filter". When a selected test has no result AND an
adapter recorded such an error, the selection is re-run ONCE in NUnit's OWN selection language:
`-- NUnit.Where=test=~'^<name>$'||…`, without `--filter`. It MUST run the selected tests only:
running the whole project starts tests nobody chose, and on a four-framework repository such a
run never ended (#705). The names are anchored regexes because NUnit adapter 6 matches no name
with a space by `test ==`. Another adapter ignores the setting and runs everything, as does a
selection too wide for one command line; the outcomes are picked out of the report by name
either way. The retry happens only on the adapter's own say-so — never on a filter that
legitimately matched nothing. A DEBUG run earns the retry only when that error's text is the
adapter's refusal ("… in selection expression"): a stopped or crashed host is no refused filter ([DEBUG-FEATURES-TESTS] rule 4). The
retry's host waits like the first, and the Debug profile attaches to it.

## Execution and Outcome Attribution `[TEST-RUN-TRX]`

A run starts ONE `dotnet test` invocation per selected owning project, never one per test:
a class of twenty tests otherwise pays twenty restores and builds, which exceeds any sane
timeout on a Windows agent. Each invocation includes every selected test owned by that project
and builds only its dependency graph ([TEST-BUILD-GRAPH]). When ownership is unavailable, use
the original safe discovery target. Per-test outcomes come from the TRX reports VSTest writes:

* `--logger trx` is used WITHOUT `LogFileName`. A solution runs one VSTest session per
  project, and a fixed file name makes each session overwrite the previous one, losing every
  project's results but the last. Auto-named, VSTest writes `<name>.trx`, `<name>[1].trx`, …
  and every `.trx` created by the run is read back.
* A result's `testName` is the DISPLAY name. The fully-qualified name is reconstructed from
  the test's definition as `TestMethod/@className` + `.` + `TestMethod/@name`, which
  reproduces `TestCase.FullyQualifiedName` exactly for all three frameworks in both
  languages.
* TRX outcomes map onto the Testing API as `Passed` → passed, `Failed`/`Error`/`Timeout`/
  `Aborted` → failed, `NotExecuted`/`Inconclusive` → **skipped**. A skipped test MUST NOT be
  reported as a failure.
* A data-driven test writes one TRX entry PER ROW under the SAME fully-qualified name. The
  merged outcome is the WORST row's, and the durations sum. Keeping the last row seen would
  report a green tree for a theory whose second row failed.
* The assertion text and stack trace come from the TRX `ErrorInfo`, so a failure shows what
  actually went wrong instead of a generic "Test failed".
* A selected test with no TRX entry is reported as **errored**, carrying the process-level
  failure (a build error) or a note that the filter matched nothing. It is never silently
  reported as a pass.

### Test output `[TEST-RUN-OUTPUT]`

What a test WRITES is shown in the Test Results view, in the place its framework sends it.
xUnit documents the text as "wrapped up into the XML output" for the runner to surface; a
reader that keeps only the verdict and the assertion text shows it nowhere. Measured against
real builds, the frameworks send it to one of two places:

| Framework | Captured into the test's own result | The runner's console only | Not captured |
|---|---|---|---|
| xUnit 2 (VSTest) | `ITestOutputHelper` | — | Console, Debug, Trace (by design) |
| xunit.v3 (MTP) | `ITestOutputHelper`, `TestContext.Current.TestOutputHelper`; Console out and error with `[assembly: CaptureConsole]`; Debug and Trace with `[assembly: CaptureTrace]` | diagnostic messages, when `diagnosticMessages` is on | — |
| NUnit (both runners) | `TestContext.Out`, `TestContext.WriteLine`, `TestContext.Error`, Console out and error | `TestContext.Progress` (MTP; VSTest prints it only above its default verbosity) | Debug, Trace |
| MSTest (both runners) | `TestContext.WriteLine`, Console out and error, Debug, Trace, `Logger.LogMessage` | — | — |

* A test's own output is read from every report shape: `<Output><StdOut>`, `<StdErr>` and
  `<DebugTrace>` (VSTest `--logger trx`, MTP `--report-trx`), and one
  `<Output><TextMessages><Message>` per line (xUnit's own `--report-xunit-trx`). XML character
  references are decoded: VSTest writes every CR as `&#xD;`, and the failure text read beside
  it ([TEST-RUN-TRX]) is decoded the same way.
* It is appended with `TestRun.appendOutput(text, undefined, test)`, attached to THAT test.
  Line breaks are CRLF, as `appendOutput` requires; a bare LF renders as a staircase in the
  results terminal.
* A test that wrote nothing appends nothing. A failing test's output is appended as well as
  its failure message, never instead of it. Only the tests a run SELECTED are shown output,
  even when an unfiltered retry ([TEST-FILTER-ESCAPE], [TEST-MTP-RUN]) ran others.
* The rows of a data-driven test share one id ([TEST-RUN-TRX]); the merged result keeps every
  row's output, in report order. The worst-row merge must not drop the passing rows' lines.
* The runner's own console — `dotnet test`, or each MTP module's — is appended to the run with
  no test, so what a framework prints there (NUnit's progress, xUnit's diagnostic messages, the
  run summary, a build error) is in Test Results as the run's output.
* Debug shows the same. A VSTest debug run writes its usual report, and so does every debugged
  MTP module built with a reporter ([TEST-MTP-DEBUG]); one built with neither writes none, so
  only what its console prints reaches the run's output and the debug terminal.

## Microsoft.Testing.Platform: which runner `[TEST-MTP-DETECT]`

Microsoft.Testing.Platform (MTP) is the second .NET test runner. A test project that uses it
builds to an EXECUTABLE test module, and that module — not `vstest.console` — discovers and
runs its own tests. On the .NET 10 SDK, MTP v2 removed the VSTest shim, and `xunit.v3` 4.0.0
uses MTP v2 by default. Such a project is invisible to every VSTest command:

* `dotnet test --list-tests --nologo` — `--nologo` is not a valid MTP option. The SDK exits
  with code 5 and lists no test.
* `dotnet vstest <module>` — the module has no VSTest test host, so discovery dies with
  "The application to execute does not exist: …testhost.dll".
* `dotnet test --filter … --logger trx` — neither option exists in MTP mode.

The runner is chosen PER TARGET, not per project. The SDK makes MTP all-or-nothing: when
`global.json` opts in, a VSTest project in the same solution is an error. SharpLsp chooses
in three steps:

1. Find the nearest `global.json` above the target. Read it with a JSON parser, never with a
   regular expression or a string search. `test.runner` equal to `Microsoft.Testing.Platform`
   (letter case ignored) selects MTP immediately, and the two doomed VSTest passes are not
   run at all.
2. With no opt-in, read the RESTORED package graph before any VSTest pass runs: a project
   whose `obj/project.assets.json` holds `Microsoft.Testing.Platform` or
   `Microsoft.Testing.Platform.MSBuild` — directly or transitively, which is how `xunit.v3`
   and TUnit carry it — is evaluated by MSBuild at once, and a target every evaluation names
   an MTP project for goes straight to MTP (#581): the .NET 10 SDK's VSTest target refuses
   such a project outright ("Testing with VSTest target is no longer supported"), so the
   pass MUST NOT run for it. A VSTest test project BESIDE those modules — one MSBuild did not
   name an MTP application whose restored graph holds `Microsoft.NET.Test.Sdk` — is still
   VSTest's: the VSTest passes run for THAT project alone, one project at a time, and its
   tests join the same listing, each owned by its project, so a run routes them to VSTest
   ([TEST-MTP-ROUTING]). Dropping them listed a mixed solution's MTP tests only. The graph is a JSON document and is parsed, never searched; a
   project nothing has restored yet is left alone, and the graph never overrules MSBuild —
   `IsTestingPlatformApplication` decides that a project IS an MTP application, so a library
   that merely references the package stays a library and never builds as a module.
3. Otherwise run the VSTest passes first. Only if they produced no fully-qualified name does
   SharpLsp ask MSBuild — exhaustively, so this probe also catches a project nothing had
   restored when step 2 ran, and one that sets `IsTestingPlatformApplication` itself with no
   MTP package at all. A project whose `IsTestingPlatformApplication` property is `true` is
   an MTP test module. `IsTestProject` MUST NOT be used for this: `xunit.v3` leaves it
   empty.

This order costs a VSTest solution that lists tests one JSON read per project, and keeps the
MTP probe out of the hot path for every sweep that already worked. The probe itself runs on
every sweep that attributed no assembly — a library solution with the Testing view open, a
VSTest solution that fails to build — so it MUST NOT build anything unless MSBuild names an
MTP project: the VSTest passes have already restored the target, the probe EVALUATES first,
and only an MTP project earns a build ([TEST-MTP-MODULES]). A solution with no MTP project
is built exactly as often as the VSTest passes build it, and a failing build is not repeated
before its error row appears.

## Microsoft.Testing.Platform: the test modules `[TEST-MTP-MODULES]`

MTP prints no `Test run for <assembly>` banner, so the assemblies cannot be scraped out of a
listing. They come from MSBuild, which is the only source that survives a custom
`AssemblyName`, a custom `OutputPath`, an `ArtifactsPath` or a `RuntimeIdentifier`:

1. `dotnet build <target>` once. It builds the same projects a VSTest sweep builds.
2. The target's projects, resolved exactly the way `dotnet` resolves the target:
   * a solution: `dotnet sln <solution> list`. Lines are classified one by one; the header is
     not a path, and the paths are RELATIVE to the solution;
   * a project file: that ONE project, never the projects beside or below it;
   * a folder: the single project or solution file DIRECTLY in it. `dotnet` refuses a folder
     holding several (MSB1011) or none (MSB1003), and so does this: the folder is never
     walked. Walking it listed modules an EARLIER build had left on disk as if they were live,
     while every run's build failed.
3. `dotnet msbuild <project> -getProperty:IsTestingPlatformApplication -getProperty:TargetPath`
   ONCE per project. `TargetPath` of an MTP project is its test module; a multi-targeted
   project reports an empty `TargetPath` and is re-evaluated once per framework.
4. Only modules that exist on disk are kept.

The ORDER of steps 1–3 depends on who restored the target. `IsTestingPlatformApplication` comes
from the test framework's package, so an unrestored MTP project evaluates as an ordinary one:
with the `global.json` opt-in nothing has restored the target yet, and the build comes first.
The probe after the VSTest passes ([TEST-MTP-DETECT]) runs on a target they have just restored,
so it evaluates first and builds only when an MTP project was found.

A scan that went wrong and found nothing is NOT an empty answer. A target `dotnet` refused, or
a build that failed before any module existed, reaches the user as an error row carrying the
`dotnet` diagnostic — never as an empty tree.

A multi-targeted project reports one module per target framework. They are ONE project and
MUST collapse to one tree root, by the same union rule as [TEST-DISCOVERY-FQN].

## Microsoft.Testing.Platform: discovery `[TEST-MTP-DISCOVERY]`

Each module is asked directly: `dotnet exec <module.dll> --list-tests json --no-banner`.
`dotnet test` cannot be used here — it does not forward the `json` argument (dotnet/sdk#49754)
— and `dotnet exec` runs the module on every platform without an apphost or an execute bit.

A module that refuses `--list-tests` in the voice of the `xunit.v3` runner —
`error: unknown option: --list-tests`, lower-cased, unquoted, ANSI-painted — is one that
stopped delegating to MTP's option manager (`xunit.v3` does so whenever a project sets no
`UseMicrosoftTestingPlatformRunner`, 4.0.0 included). It is asked again, once, with the
runner's own command:

```
dotnet exec <module.dll> -list full/json
```

The answer is one JSON array, one node per test case, and the same three-field discipline
holds: the id is `Class` + `.` + `Method` — the `className` + `.` + `name` pair the module's
own TRX report carries, and NEVER the display name, which `-methodDisplay method` reduces to
the bare method name (#180); the uid is the node's `ID`, verbatim, and a theory lists ONE
node because `xunit.v3` does not pre-enumerate by default, so rows collapse exactly as
[TEST-DISCOVERY-FQN] requires; the node carries no location, so [TEST-GOTO-SOURCE] locates
the test from the workspace symbols. Which command a module answers is LEARNED from the
module itself, per sweep — never assumed from a package version — and the run plan remembers
it for every run the tree starts ([TEST-MTP-RUN]).

The module answers with a JSON document on standard output:

```json
{ "schemaVersion": 1,
  "tests": [ { "uid": "9e472c8a…", "displayName": "Cs.Xunit.Mtp.CalculatorTests.Adds_TwoNumbers",
               "type": { "namespace": "Cs.Xunit.Mtp", "typeName": "CalculatorTests",
                         "methodName": "Adds_TwoNumbers" },
               "location": { "file": "…/CalculatorTests.cs", "lineStart": 7, "lineEnd": 7 } } ] }
```

Three fields, three jobs, and they MUST NOT be confused:

* **`type`** gives the test item's id, as `namespace` + `.` + `typeName` + `.` + `methodName`.
  The id MUST come from here and never from `displayName`. MSTest reports the BARE method
  name as its display name — `Adds_TwoNumbers`, with no namespace and no class — which is the
  same defect as issue #180. `type` also carries no row data, so the rows of one data-driven
  test collapse onto the one id they share, exactly as the VSTest path requires. The
  reconstructed id is identical to the `className` + `.` + `name` pair the TRX report holds,
  so [TEST-RUN-TRX] attributes MTP outcomes with no change at all.
* **`uid`** is the run key, and nothing else. Its shape is the framework's business: a SHA-256
  digest for `xunit.v3`, a GUID for MSTest, and the decorated name
  `Cs.Nunit.Mtp.CalculatorTests.Adds_Case(2,2,4)` for NUnit. It is never shown and never
  parsed. One id can own SEVERAL uids — one per row of a data-driven test — and running that
  id runs all of them.
* **`location`** gives the test item its file and line. NUnit sends none, so the field is
  optional and its absence is not an error.

A module on a platform older than MTP 2.3 — MSTest 3.11 carries 1.9 — takes no argument after
`--list-tests`. It refuses `json` with exit code 5 and the line `Option '--list-tests' from
provider '…' (UID: …) expects no arguments`. A line that STARTS `Option '<name>'` and says what
it expects names the refused option exactly as `Unknown option '<name>'` does ([TEST-MTP-RUN]),
and the module's warning says its platform is older than 2.3 and to update the test framework
package — never a bare "listed no test".

The reader tolerates a leading blank line and a byte-order mark, and it starts at the first
`{`. An unknown `schemaVersion` produces a warning, not an exception. A module that fails to
list leaves the other modules alone, the same contract as [TEST-DISCOVERY-FQN].

A valid schema-version-1 document with `tests: []` is successful empty discovery,
including MTP's no-tests exit code 8. Refresh MUST remove the deleted tests and their cached
results. A killed process, failed build, unknown schema, malformed document or unusable test
nodes MUST NOT be mistaken for that success: unsuccessful empty discovery preserves the
previous tree and results. `test-explorer-mtp-release.test.ts` proves both branches with real
C# and F# projects (#299).

## Microsoft.Testing.Platform: runs `[TEST-MTP-RUN]`

Each module's target is BUILT first, then each module is invoked once for the whole selection,
never once per test:

```
dotnet build <project> --nologo -p:Configuration=<configuration>
dotnet exec <module.dll> --filter-uid <uid> <uid> … \
    --report-trx --report-trx-filename <module>.<n>.trx \
    --results-directory <dir> --no-banner --no-ansi
```

* The build is the one `dotnet test` performs on the VSTest path. `dotnet exec` builds
  nothing, so without it a test edited since the last discovery would run from its STALE
  module — reporting the old outcome, caching it and painting it on the status lens. What is
  built is the module's owning PROJECT and its transitive references, each project once per
  run ([TEST-BUILD-GRAPH]), using the current test configuration ([TEST-BUILD-CONFIGURATION]).
  Discovery records that project through MSBuild. If ownership is unavailable, retain the
  original safe discovery target; never guess a project or substitute the run's working
  directory. A FAILED build fails that target's modules with the build's output; the
  modules an earlier build left behind MUST NOT be run instead, and another target's modules
  are unaffected. A selection that starts no module builds nothing, and ⏹ kills the build
  like any other invocation.

* After that build, resolve the CURRENT modules through MSBuild again, without a second
  build. `OutputPath`, `AssemblyName` and target frameworks can change between discovery and
  Run. Neither filtered nor unfiltered execution may use the obsolete discovery-time DLL,
  even when it still exists. Resolution failure fails the target instead of falling back to
  obsolete modules. `test-explorer-mtp-release.test.ts` retains the old passing binary while
  requiring the edited assertion's failure from the new output in both C# and F# (#298).

* The uids a filtered run sends are read off the REBUILT module, never off the discovery that
  preceded it: after the build, each module the selection touches is listed again
  (`--list-tests json`) and the selected ids resolve to the uids THAT build reports. A uid is
  the module's own key and frameworks derive it from more than the test's name — `xunit.v3`
  hashes a data row's arguments into it, MSTest keys a row by its position — so a row ADDED
  since discovery, or an `xunit.v3` row whose data was EDITED, has a uid discovery never saw.
  Filtering by the old uids runs every row EXCEPT the one the user just wrote, and a row the
  edit turned red reports green. An unfiltered run lists nothing. A failed listing may keep
  known uids only for the same current module path; a valid empty listing clears its uids.
* `--filter-uid` takes LITERAL values, so the [TEST-FILTER-ESCAPE] grammar does not apply and
  MUST NOT be used. An NUnit uid contains parentheses and commas; escaping them would make it
  match nothing. The uids are still BATCHED against the Windows 32 767-character
  command-line ceiling, for the same reason the VSTest filter is.
* An empty selection means "run everything", and then no `--filter-uid` is sent.
* A module the selection does not touch is not started at all.
* `--report-trx-filename` is unique per INVOCATION across the whole run: `<n>` counts every
  invocation the run starts, batches and retries included. Two invocations writing one file
  name into the shared results directory would overwrite each other — the defect
  [TEST-RUN-TRX] avoids with auto-naming under VSTest — and the second report would then be
  skipped as already present. Numbering per MODULE is not enough: the target frameworks of
  one project build modules sharing ONE file name (`bin/Debug/net9.0/Foo.dll` and
  `bin/Debug/net10.0/Foo.dll`), and a test failing on one framework only would be reported
  as passed.
* `--no-progress` MUST NOT be used. MTP 2.3 deprecated it and prints a warning on every run.

The TRX report is read back by the reader [TEST-RUN-TRX] already specifies, and the worst-row
merge, the skip mapping and the assertion text all behave the same.

A framework bridged onto MTP can translate `--filter-uid` back into a VSTest filter
EXPRESSION and then REFUSE its own translation. NUnit does exactly that for any uid carrying
a SPACE — which is every idiomatic F# backtick binding, and the same refusal
[TEST-FILTER-ESCAPE] records for the VSTest path:

```
Unhandled exception. NUnit.VisualStudio.TestAdapter.TestFilterConverter.TestFilterParserException:
Unexpected FQN 'case\(2,2,4\)' at position 46 in selection expression.
```

The whole module then reports nothing, and perfectly runnable tests show as phantom
failures. The remedy is the one [TEST-FILTER-ESCAPE] already sets for VSTest: when a module
FAILED and left a selected test unreported, that module is re-run ONCE without a filter and
the outcomes are picked out of its report by name. Slower, but correct — and only ever when
the module failed, never on a selection that legitimately matched nothing. A retry's counts
REPLACE the refused attempt's; counts are summed only ACROSS modules.

Invocations that answer for DIFFERENT tests — two batches of one module, two modules, two
runners ([TEST-MTP-ROUTING]) — KEEP every failure when they merge: one that reported nothing is
never rescued by one that reported something, because its failure is the only account its
tests get. A solution where one project has neither supported TRX reporter
therefore still shows that project's tests the message naming the package, whatever the
other projects reported. Within one module the same rule is what makes the retry reachable: a
selection spanning several batches whose LATER batch holds the refused uid still carries that
batch's failure, so the refusal is retried instead of hidden behind the earlier batch's
results. Only the unfiltered retry — the same tests again — replaces a failure with results,
and its result for a test an accepted batch already ran replaces that batch's, so the test is
shown one duration and its output once ([TEST-RUN-OUTPUT]).

`--report-trx` is an EXTENSION, not part of MTP. A module that does not register
`Microsoft.Testing.Extensions.TrxReport` rejects the option and exits with code 5, printing
`Unknown option '--report-trx'`. xUnit supplies its own reporter without that package:
`--report-xunit-trx --report-xunit-trx-filename <module>.<n>.trx`. A non-debug invocation that
rejects `--report-trx` MUST retry once with those two options, preserving its literal UIDs,
results directory, report name, coverage options, and cancellation. Argument validation
has run no tests, so this does not execute a test twice. A failed test, timeout, cancellation,
or debug invocation MUST NOT trigger reporter negotiation. If the runner also rejects the
xUnit option, retain the original diagnosis naming `Microsoft.Testing.Extensions.TrxReport`.
Both C# and F# xUnit projects MUST run without the optional package, including theory rows
and individual selection. A runner with neither reporter must still explain the missing
package rather than report an unexplained empty run.

Coverage is also an extension. MTP has no `--collect:"XPlat Code Coverage"`; it takes
`--coverage --coverage-output-format cobertura`, and it writes `<guid>.cobertura.xml`
DIRECTLY into the results directory, not one level below it as `coverlet.collector` does.
[TEST-COVERAGE] therefore reads both depths. A module that does not reference
`Microsoft.Testing.Extensions.CodeCoverage` rejects `--coverage` with exit code 5 and runs NO
test, so Run with Coverage reports every selected test as not run with the message naming
that package, exactly as the TRX message names its own.

A module the discovery sweep learned speaks the `xunit.v3` runner's own console
([TEST-MTP-DISCOVERY], #581) is RUN on that console, never on MTP's:

```
dotnet exec <module.dll> -noLogo -noColor     -result-trx <results-directory>/<module>.<n>.trx     -id <uid> -id <uid> …
```

`-id` takes the listing's `ID` verbatim and repeats, so the literal-value and batching rules
of `--filter-uid` carry over unchanged; `-result-trx` takes the report's whole path — the
runner has no `--results-directory` — and is built in, so no reporter is negotiated and no
package is missing; the report names carry the same per-invocation uniqueness. Its TRX is the
same document [TEST-RUN-TRX] reads, written by the runner itself: `TestMethod` carries the
clean `className` and `name`, so theory rows collapse onto one id and the worst row wins as
everywhere else. The runner has no coverage option at all: a Coverage request still RUNS the
selection and says so in the extension log, rather than refusing a command line that would
fail a run that could have run. A module no sweep classified that refuses the MTP options in
the runner's own voice is retried ONCE on this console before its tests are reported as not
run — the module was rebuilt since discovery, or discovery predates #581. Debug of such a
module runs it WITHOUT `-waitForDebugger`: the runner never announces a test host pid, so a
wait could only hang until the ceiling; the run's outcomes still report, and the module's
tests still execute.

## Discovery targets `[TEST-DISCOVERY-TARGETS]`

With a solution loaded, the one discovery target is that solution. With none, each workspace
folder whose top level holds a `.sln`, `.slnx`, `.slnf`, `.csproj`, `.fsproj` or `.vbproj` file
(in any case; a directory with such a suffix does not count) is a target.
A folder with none of those MUST NOT be enumerated: `dotnet test` cannot resolve it (MSB1003),
so listing it only adds a "Test discovery failed" row for a folder that never had a test
project at its top level.

A folder that cannot be read stays a target, so `dotnet` refuses it and the failure reaches the
user as an error row ([TEST-MTP-MODULES]) rather than as an empty tree.

The target set is reactive: creating or deleting one of those files rediscovers with no manual
refresh. Build monitoring ([TEST-REACTIVITY-BUILD]) watches every workspace folder regardless, so
a project created and built in a folder that had none is still observed.

## Microsoft.Testing.Platform: two runners in one tree `[TEST-MTP-ROUTING]`

The runner is chosen per discovery TARGET ([TEST-MTP-DETECT]), and a multi-root workspace
with no solution loaded has one target per eligible folder; one solution can also hold a VSTest
project beside an MTP one ([TEST-MTP-DETECT]). One tree can therefore hold VSTest tests
beside MTP tests, and one ▶ can select from both. Each test MUST go to the runner that
discovered it:

* An MTP module OWNS the ids its listing reported. Every other id is a VSTest filter value,
  exactly as it was before MTP existed, and runs through `dotnet test`.
* When only one runner was discovered, it gets every id — an id nothing owns still goes where
  it always went.
* ▶ on the whole tree (no ids) starts BOTH runners over everything; a selection is split by
  ownership, and a runner left with no id is not started.
* The two outcomes merge with every failure kept ([TEST-MTP-RUN]), and every entry point
  goes through the same routing: the Run, Debug and Run-with-Coverage profiles and the status
  CodeLens's single-test run.

What the controller knows about the runners — the MTP plan, and whether any target was
VSTest — changes ONLY when the tree does. A sweep that keeps the standing tree because every
target failed ([TEST-REACTIVITY]) keeps the plan that runs that tree too: replacing the plan
with one whose modules listed nothing left every test of the kept tree "No result reported".

## Microsoft.Testing.Platform: debugging `[TEST-MTP-DEBUG]`

An MTP module IS the test host: there is no `testhost.dll` grandchild. The debug run sets
`TESTINGPLATFORM_WAIT_ATTACH_DEBUGGER=1` in the module's environment — beside VSTest's
`VSTEST_HOST_DEBUG=1`, because each runner ignores the other's variable — and no command-line
option. The module then prints

```
Waiting for debugger to attach... Process Id: 212243, Name: dotnet
```

and waits. The announcement carries the same `Process Id: <pid>, Name: <name>` text as
VSTest behind its own prefix. The pid reader accepts exactly those two forms, each at the
START of the line: VSTest's bare `Process Id:` and MTP's `Waiting for debugger to attach...
Process Id:`. It MUST NOT find the text anywhere else in a line — a debug run scans all of
the run's output, and a test or a logger printing "Process Id: 1234" mid-line would aim the
debugger at its number. Everything else in [DEBUG-FEATURES-TESTS] is unchanged: one
invocation, attach to the announced pid, mirror the output into the terminal, and write no
result to the cache.

A debug run passes the report a module was built with, recognised by the assembly its build puts
beside it, so its debugged tests get their verdicts and what they wrote ([TEST-RUN-OUTPUT])
exactly as a Run reports them:

* An `xunit.v3` module (`xunit.v3.core.dll`) passes xUnit's own `--report-xunit-trx`. That
  reporter runs INSIDE the test host: one process, one session.
* Any other module with `Microsoft.Testing.Extensions.TrxReport.dll` — MSTest carries it, NUnit
  needs the package — passes `--report-trx`. That extension runs the module under a test host
  CONTROLLER, which launches the real test host as a child with the controller's own environment
  and command line, and BOTH wait for a debugger. The controller is the process SharpLsp started;
  its test host is not. So when a pid SharpLsp did not start announces itself while a session is
  attached to one it did start, that session is a controller's. The Debug profile RELEASES it: it
  DETACHES, never terminates — a test host's own Stop ends it ([DEBUG-FEATURES-TESTS] rule 4), but
  this one is still serving its test host and writes the report when that host exits — and the
  detach is no Stop of the run. The test host's session is the one left.
* A module with neither has no per-test report. Its exit code is no verdict either, because a
  failing test exits non-zero by design and stopping the debugger ends the module however it
  ends. So its MTP tests are left without a verdict, never painted "No result reported".

A debugged module is never re-run unfiltered, which would only start another waiting module. So
a debugged NUnit module (`NUnit3.TestAdapter.dll`) whose selection holds a uid with a SPACE
starts UNFILTERED: NUnit refuses that uid ([TEST-MTP-RUN]) by THROWING, and under a debugger the
unhandled exception stops the module instead of ending it. Every test of the module runs, the
selected tests' breakpoints bind, and only the selected tests are reported. A run that FAILED —
a build error, a refused option, a kill — still reports that failure on every selected test.

## Microsoft.Testing.Platform: measured packages `[TEST-MTP-MEASURED]`

The [TEST-MTP-DETECT] through [TEST-MTP-DEBUG] rules come from real probe projects on the
pinned SDK (10.0.303), not from documentation. A package set that changes any cell below
changes a rule above, so this table is re-measured whenever the fixtures' pinned packages move.

| Package set | MTP | `--list-tests json` | `--filter-uid` | `--report-trx` |
|---|---|---|---|---|
| `xunit.v3` 4.0.0 | 2.3.3 | yes | yes | optional extension; the built-in `--report-xunit-trx` also works |
| `MSTest` 4.4.0 | 2.x | yes | yes | built in |
| `NUnit` 4.4.0 + `NUnit3TestAdapter` 6.3.0 | 2.x | yes | yes | needs `Microsoft.Testing.Extensions.TrxReport` |
| `MSTest` 3.11.0 | 1.9.0 | no: "expects no arguments" | yes | built in |

The fixtures therefore pin MSTest 4.4.0, NUnit3TestAdapter 6.3.0 and `xunit.v3` 4.0.0, which
all carry MTP 2.3 or later.

SharpLsp drives modules through the command line, not MTP's server mode (`--server jsonrpc`),
which Visual Studio and Rider use. Server mode would stream results, cancel in-process and carry
locations without extension packages. The command line reuses the whole TRX pipeline both
runners share. Revisit server mode if requiring `Microsoft.Testing.Extensions.TrxReport` proves
a burden for users.

## Reactivity `[TEST-REACTIVITY]`

Discovery runs a full build, so it is NOT a side effect of merely loading a solution. Only
once the user has engaged the Testing view — revealed it (`resolveHandler`) or pressed
refresh (`refreshHandler`) — does the controller become active. From then on a change to the
shared `state.solutionPath` signal reactively re-discovers with no manual refresh, debounced
by one second to collapse the burst a solution load emits. A monotonic generation counter
ensures a superseded sweep never clobbers a newer one. A superseded sweep applies nothing, so
whoever awaited it — a refresh, the view's first reveal — resolves only once the NEWEST sweep
has applied. Resolving at once left the previous solution's tree on view as if it had just been
discovered.

Every `dotnet` invocation the controller makes is serialized through a single queue.
Discovery builds the solution and a run rebuilds the same projects, so two overlapping
invocations race on the shared `bin/`/`obj/` output and VSTest dies with "The application to
execute does not exist: …testhost.dll". `whenIdle()` resolves once the queue has drained.

A discovery sweep is ONE job in that queue: every target listed AND the result applied — the
tree, and the runners that run it ([TEST-MTP-ROUTING]). A run pressed while a sweep is listing
waits behind it, and must run with what that sweep found. Applying the result after the queue
had already moved on sent that run to the runners of the sweep BEFORE it: a project just moved
onto MTP went to `dotnet test --filter … --logger trx`, which MTP refuses with exit code 5, and
a Debug press left the module waiting for a debugger that never came.

### Build completion `[TEST-REACTIVITY-BUILD]`

A successful extension Build or Rebuild invalidates discovery immediately, even before the
Testing view is opened. The LSP also monitors compiler outputs and MSBuild file lists under
the discovery targets with the shared lspkit native watcher. It coalesces output writes and
sends `sharplsp/buildCompleted` once per project build: 500 ms after MSBuild's file list, the last file a
build writes, or 2 s after the last assembly when an incremental build leaves the list unchanged.
A pause between the outputs of one build never announces it twice (`src/proofs/BuildSettling.lean`). The client updates its
shared build-completion signal; discovery publishes one atomic signal snapshot containing
the tree and its matching runner plans. Neither path requires a click or manual refresh.

Build-triggered discovery lists existing outputs without building or restoring, for VSTest
and MTP alike, so monitoring cannot cause a build/discovery feedback loop. Source writes and
output reads do not trigger discovery. Changing solutions replaces the watched roots;
restarting the LSP reattaches them, and shutdown releases the watchers. Failed extension
tasks do not announce a successful build. Existing generation, queue and failed-sweep rules
continue to preserve the current tree when output listing fails.

A build completion during a building discovery sweep waits for that entire sweep,
including every workspace folder, before listing outputs. Pending completions coalesce
to the latest revision; they never supersede discovery before an unbuilt target is built.
Disposing the controller cancels deferred refreshes.

When a `noBuild` sweep fails for a target with no discovered tests (for example, an unbuilt
Debug configuration whose `bin/Debug/*.dll` outputs do not exist yet), the controller records
a fingerprint of compiled assemblies under `bin/<configuration>` in centralized Signals state
(`test-state.ts`). Subsequent `noBuild` sweeps skip that target without spawning `dotnet` while
its output fingerprint is unchanged; repeated failing churn applies exponential backoff
(5 s → 15 s → 45 s → 60 s cap). A real build that succeeds, switching solutions, or a manual
full discovery (`discover(false)`) clears the target's backoff immediately.

## Environment `[TEST-ENV-LOCALE]`

Every outcome the extension parses is decided by matching ENGLISH text the .NET CLI and
VSTest emit (`Passed!`, `Error Message:`, `Test run for `). Those strings are localized, so
`DOTNET_CLI_UI_LANGUAGE=en-US` is pinned on every spawned `dotnet` process. Without it a
German or Japanese Windows install parses nothing and reports every test as failed.

`dotnet` children are spawned with a 600 s ceiling and a 64 MiB stdout buffer. Node's
defaults — 1 MiB and no timeout on `execFile` unless set — are blown by a cold restore on a
Windows agent, which surfaced as "Test execution error" with no further detail.

## Test Status Lens `[TEST-STATUS-LENS]`

`sharplsp.testLens.enabled` (default true) puts a CodeLens above every C# and F# test method
showing its last known result plus Run and Debug actions. The status title reflects the
Testing API's three states: `$(pass) Passed (<duration>)`, `$(debug-step-over) Skipped`,
`$(circle-slash) Not run`, and `$(error) Failed: <assertion text>`.

## Coverage `[TEST-COVERAGE]`

The Run-with-Coverage profile adds `--collect:XPlat Code Coverage` and points
`--results-directory` at a freshly emptied `<solution folder>/.sharplsp-coverage` — reusing the
directory would show the previous run's report. The collector writes one Cobertura report per
INVOKED test project, each in its own run-id folder one level down, and **every** one of them is parsed
into `vscode.FileCoverage` entries and attached to the run; taking only the first drops every
other project's coverage, and which one is "first" is directory order. An MTP run collects
with `--coverage --coverage-output-format cobertura` instead, and that extension writes
`<guid>.cobertura.xml` DIRECTLY into the results directory. Both depths are read, so one
rule covers both runners ([TEST-MTP-RUN]). Per-file detail is
resolved lazily through `loadDetailedCoverage`.

An assembly-root selection invokes only that root's owning project and builds its transitive
references ([TEST-BUILD-GRAPH]). It writes one real TRX and one coverage report for that owner;
unselected test projects are neither built nor executed, their assemblies and cached results
remain unchanged, and no empty sibling report is fabricated. Selecting both owning projects
produces both reports, and their executed lines are merged without dropping either project.

`coverlet.collector` leaves the TEST assembly out of its report by default
(`IncludeTestAssembly` is false) and only reports assemblies the run actually loaded, so a
coverage fixture has to be a library plus a test project that exercises it — a solution of
nothing but test projects yields a valid, empty report.

## Testing `[TEST-EXPLORER-TESTS]`

Coverage is end-to-end only, inside the real VS Code extension host, against real projects
the `dotnet` CLI built — never mocks and never a hand-authored `.sln`. The suites live in
`src/editors/vscode/src/test/suite/`:

| Suite | Scope |
|---|---|
| `test-explorer-e2e.test.ts` | discovery of a mixed C#/F# xUnit solution, tree shape, reactive reload, refresh, the discovery parsers over a REAL listing, Windows listing shapes, assembly batching |
| `test-explorer-frameworks.test.ts` | xUnit, NUnit and MSTest × C# and F# in one solution: every FQN shape discovered and run |
| `test-explorer-outcomes.test.ts` | run profiles, pass/fail/skip attribution, assertion messages, multi-row theories, coverage, debug, cancellation |
| `test-explorer-windows.test.ts` | paths carrying spaces and parentheses, filter escaping, TRX and console parsing, CRLF, BOM, locale pinning |
| `test-explorer-reactive.test.ts` | debounce, generation guard, edit-then-refresh round trips, adding and removing a project, tree preserved on failure |
| `testing-lens-e2e.test.ts` | the at-cursor commands and the status CodeLens, and that the Run and Debug actions resolve the same method by name |
| `testing-lens-status.test.ts` | the STATUS lens as a real CodeLens over a built, discovered and RUN solution: "Not run" first, then each of the pass/fail/skip titles on its own method, reactive refresh with the editor open, and the enable setting governing the status as well as the actions |
| `test-explorer-names.test.ts` | the fully-qualified name reader at its boundary: a 40-hex adapter unique ID stripped, every near miss — 39 or 41 digits, no leading space, non-hex, empty or trailing brackets, the NUnit `Adds_Case(2,2,4)` shape — left verbatim, and a real listing file (BOM, CRLF, one line per theory row) collapsing to one id per test |
| `test-explorer-adapter-ids.test.ts` | an adapter that DECORATES the names it reports (`xunit.runner.visualstudio` 2.2.0): bare ids, readable labels, an unescaped filter, real TRX outcomes and a resolvable lens |
| `test-explorer-multitarget.test.ts` | a `<TargetFrameworks>` project collapsing to ONE assembly root whose names are the UNION of the frameworks' — proved with a test compiled behind `#if` into each framework's assembly and not the other's — and running both the merged root and one framework-exclusive test from it |
| `test-explorer-cancellation.test.ts` | pressing Stop, from every gesture that starts a run — the play button, Run with Coverage, a namespace row, the assembly root, a multi-select, an already-cancelled token, a late Stop, two cancellations back to back: the process TREE dies, results are suppressed, the tree stands and the `dotnet` queue drains |
| `test-explorer-coverage.test.ts` | the Coverage profile over TWO test projects covering one library: one report per project, EVERY one parsed, a freshly emptied results directory between runs, partial coverage, an empty report when nothing was loaded, and the Run profile collecting nothing ([TEST-COVERAGE]) |
| `debug-test-debugging-e2e.test.ts` | the Debug run profile on ONE test: a real DAP session attached to the waiting test host, a breakpoint in the body and in a helper, a failing test, a skipped one, `[Theory]` rows, nothing armed, and disabled/conditional breakpoints |
| `debug-test-groups-e2e.test.ts` | debugging a SELECTION: the class row, the namespace row, the assembly root, a multi-select across classes, and the unselected test that must not run |
| `debug-test-fsharp-e2e.test.ts` | F# first: a backtick name carrying SPACES debugged, its module helper on the stack, `[<Theory>]` rows, and Debug Test at the cursor |
| `test-explorer-mtp.test.ts` | Microsoft.Testing.Platform, end to end: the `global.json` opt-in and the `IsTestingPlatformApplication` probe, module resolution through MSBuild, and the tree for `xunit.v3`, MSTest and NUnit × C# and F# — including the MSTest bare display name that MUST NOT become an id, the F# backtick name carrying SPACES, and the source location the JSON listing carries ([TEST-MTP-DETECT], [TEST-MTP-MODULES], [TEST-MTP-DISCOVERY]) |
| `test-explorer-mtp-outcomes.test.ts` | MTP runs: pass, fail and skip attribution across all six projects, the assertion text, a data-driven test whose rows disagree collapsing onto one id, ▶ on one test and on a class row, ⏹, the unfiltered retry an F# NUnit refusal earns and the C# selection that must NOT be retried, and the exit-code-5 message a module without `Microsoft.Testing.Extensions.TrxReport` earns ([TEST-MTP-RUN]) |
| `test-explorer-mtp-modules.test.ts` | MTP across SEVERAL modules and after an EDIT: a multi-targeted project whose frameworks build modules sharing one file name, each report read (a test failing on one framework only is red from ▶ on the whole tree, and one TRX lands per module); a project without `Microsoft.Testing.Extensions.TrxReport` keeping its message beside projects that report results; and a test edited then run — from the Testing view and the status lens — reporting the EDITED outcome, then green again once reverted ([TEST-MTP-RUN], [TEST-MTP-MODULES]) |
| `test-explorer-mtp-sweeps.test.ts` | What ONE probe sweep costs, reaches and keeps, with builds COUNTED by a real `Directory.Build.props`: a library solution and a VSTest solution that fails to build are built no more often than the VSTest passes build them, directly and through the Testing view; a folder holding two projects (MSB1011), a folder with projects only below it (MSB1003) and a project file with an MTP project nested under it list nothing an earlier build left on disk, and an opted-in ambiguous folder is an error, not an empty tree; a sweep whose module fails to LIST keeps both the tree and the plan that runs it, so ▶ and the status lens still run it ([TEST-MTP-DETECT], [TEST-MTP-MODULES], [TEST-MTP-ROUTING]) |
| `test-explorer-mtp-batches.test.ts` | One F# NUnit module whose selection spans several `--filter-uid` batches with the refused spaced `[<TestCase>]` uid in the LAST one: the refusal still earns the unfiltered retry and every test reports its verdict, directly and from ▶ on the module's root; Run with Coverage on a module without `Microsoft.Testing.Extensions.CodeCoverage` names the package on the run and on the test, and the plain Run profile stays green ([TEST-MTP-RUN]) |
| `multiroot/test-explorer-mixed-runners.test.ts` | Runs in the SECOND editor start, a two-folder workspace: an F# VSTest folder beside a C# `xunit.v3` folder with no opt-in. Each folder is its own assembly root, found by its own runner; ▶ on each runner's tests, on a selection spanning both, on the whole tree, and the status lens all report real outcomes; and an edit in the SECOND folder is rebuilt from that folder before it runs ([TEST-MTP-DETECT], [TEST-MTP-RUN], [TEST-MTP-ROUTING]) |
| `test-explorer-mtp-fsharp.test.ts` | MTP on F#, every case the C# suites prove on one module: an F# `xunit.v3` module multi-targeted at the two newest runtimes whose `#if` bindings fail in one framework's module only — ONE tree root, a module per framework, a numbered TRX per module, each theory row its own uid; an F# `[<Fact>]` and `[<Theory>]` edited between discovery and ▶, rebuilt before they run, the rows pointing at the attribute the listing reported; and an F# project moved from VSTest onto MTP in place keeping its ids and its root ([TEST-MTP-DETECT], [TEST-MTP-DISCOVERY], [TEST-MTP-RUN], [TEST-MTP-MODULES]) |
| `test-explorer-mtp-rows.test.ts` | Data rows of C# `xunit.v3` and MSTest tests changed between discovery and ▶: a row ADDED (a uid discovery never saw, in both frameworks) turns its test red and then green again, an `xunit.v3` row whose DATA is edited runs with the new data, the untouched tests stay green, and the tree never grows a row per data row ([TEST-MTP-RUN]) |
| `debug-test-mtp-fsharp-e2e.test.ts` | The Debug profile on an F# MTP module: a backtick binding whose id carries SPACES attached to by pid and stopped in its body with its `let` bindings readable, an F# `[<Theory>]` stopping once per row with each row's arguments, and Debug Test at the cursor in the `.fs` file — none writing a result, ▶ afterwards reporting the real one ([TEST-MTP-DEBUG]) |
| `test-explorer-output.test.ts` | What a test WRITES, shown where its framework sends it: ▶ over a real VSTest solution and a real MTP solution of xUnit, NUnit and MSTest in F# and C#, one test per channel each framework captures — every line attached to its own test and to no other, a failing test keeping its output and its failure, an xUnit theory keeping each row's line under its one id, the runner's console (NUnit progress, xUnit diagnostic messages) as the run's own output, CRLF and decoded XML references throughout — ▶ on a selection whose NUnit refusal reruns everything still showing only the selected tests their output, and Debug on one test of every project of each runner showing it its output and verdict, the line it wrote proving a debugger was attached to the process that RAN it, and every other session of the press — an MTP controller's — ending before the test host's ([TEST-RUN-OUTPUT], [TEST-MTP-DEBUG], [TEST-FILTER-ESCAPE]) |
| `test-explorer-mtp-parsers.test.ts` | the JSON listing reader at its boundary: a byte-order mark, a leading blank line, an unknown `schemaVersion`, an empty `tests` array, a missing `location`, a missing `type`, and two rows collapsing onto one id with two uids; the `global.json` opt-in against every decoy that merely mentions MTP; the uid batcher; and the waiting-host pid line in BOTH its bare and its prefixed form ([TEST-MTP-DETECT], [TEST-MTP-DISCOVERY], [TEST-MTP-RUN], [TEST-MTP-DEBUG]) |
| `test-discovery-backoff.test.ts` | `#697` unbuilt F# + C# `noBuild` failure skip on unchanged outputs, exponential backoff on rapid failing churn, manual recovery + post-build `buildCompleted` refresh; `#563` lazy `workspaceSymbols` + per-test-project `projectSymbols` over 120 projects (2 test projects, 118 libraries untouched); and reactive `TestStatusLensProvider` + Cobertura coverage Signals ([TEST-REACTIVITY-BUILD], [TEST-GOTO-SOURCE], [TEST-STATUS-LENS], [TEST-COVERAGE], [VSCODE-REACTIVITY-STATE]) |

Every suite is declared in `src/editors/vscode/test-chunks.json` so it runs in the Windows
matrix ([DIST-CI-WIN-VSIX]).
