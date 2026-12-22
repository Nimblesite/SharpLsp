# CI flakes

What failed in CI from 4 to 15 December 2026 without a code fault to explain it, why, and whether it is fixed. It covers the logs of every failed job in 39 pull-request runs: 61 VS Code jobs, and the Rust, .NET, tooling, lint and Rider jobs. A flake leaves this list when its root cause is fixed; a rerun, a longer timeout or a skipped test never removes one.

A date and commit name the run a flake was last seen in. *Cause unknown* means the log does not show it.

## Still open

- [ ] **Profiler, "Run & Profile CPU to start profiling" stays `idle` for 60 s** (Windows and Linux, 14 December, `a5bc5a1c`). The launch window can expire before the poll starts. Tracked in #690.
- [ ] **Compiler Problems never appear within 15 s** (Windows, 14 December, `230df29f` and 8 December, `74ae2ad3`): "preserved timestamps cannot hide changed restore inputs", the first diagnostic report in the `lsp` chunk, and "editing during real analyzer work cancels it". Same symptom as #686; cause unknown.
- [ ] **Test Explorer, "the Cobertura reader survives empty, multi-class and malformed reports"** (Windows, 15 December, `3c103cb6`): a parser test with a 1 s budget timed out. It shares the extension host's event loop with every other suite, so another suite's stall is billed to it. Fix: run the pure parser tests under Node's test runner.
- [ ] **"live complexity thresholds 10 → 2 → 10 apply in the same compiler process", 120 s timeout** (Windows, once, 14 December, `1c131139`). Cause unknown.
- [ ] **"project node: adds .fs before the last Compile item", no hover in 90 s** (Windows and Linux in one run, 14 December, `230df29f`). Cause unknown.
- [ ] **"'Extract local function' must RESOLVE to an edit or a command"** (Windows, once, 8 December, `aaee16ca`). Cause unknown.
- [ ] **`transitive_pin_under_central_management_follows_the_pinning_setting` still sees NU1903 after the pin** (Linux, once, 9 December, `734c2497`). Cause unknown.
- [ ] **F# MTP project compiled again by the first Run after discovery** (seen locally under load, not in these logs). Tracked in #733.

## Fixed in v0.42.0

- [x] **"MSBuild did not finish in time" after an F# load of 197 s instead of 15 s** (Linux tooling job, once, 22 December, `f7a9f901`). A product fault: a compiler, and every `dotnet` it or the host ran, held the host's own input, which is the editor's connection, and could wait on it forever or take messages from it. Background processes now read nothing ([SIDECAR-STARTUP-SPAWN]). That it caused this hang is likely but not proven by the log; it may also explain some of the *cause unknown* entries above.
- [x] **Proofs folder stays empty, or keeps a deleted proof, for 20 s** (Linux, twice, 22 December, `f7a9f901` and `2d7bb268`). A product fault: on Linux VS Code starts to watch a new folder without looking at what is already in it, so nothing below it is ever announced. A new folder is now searched, and the folders on show are checked for entries that came or went ([VERIFY-UI-SOLUTION-EXPLORER]).
- [x] **"proofs come and go in folders the editor never watches" times out** (Linux and Windows, every run, 22 December, `9083bbd3`). A test fault, reproduced in a Linux container: a `files.watcherExclude` added while VS Code runs is not applied there. The test host now starts with the exclusion ([VERIFY-UI-SOLUTION-EXPLORER]).
- [x] **Rider plugin: Maven Central answers 429** (Linux, 22 December, `2d7bb268`). The build leg cached everything but the test classpath, so every test run downloaded it again. The build leg now fetches it too ([DIST-CI-BUILD-CACHE]).
- [x] **A request sent as the compiler dies fails with `Broken pipe`** (Linux, 22 December, `84cbaa81`). A request the dying compiler never received goes to its replacement ([SIDECAR-RECOVERY-EXITED]).
- [x] **Code lens test answered -32802** (Linux, 22 December, `84cbaa81`). Another request may take the compiler from a lens, and an editor then asks again; the test now does too ([SHARPLSP-FEATURES-CODE-LENS]).
- [x] **Test Explorer, two projects writing one VSTest log** (Windows, 22 December, `84cbaa81`). Each project has its own log.
- [x] **Windows `workspace` shard stops responding after a 120-project solution is deleted** (22 December, `84cbaa81`). Each project outside the workspace had an editor file watcher; now none has ([VSCODE-REACTIVITY-WATCHERS]).

## Fixed in v0.41.1

- [x] **Real repository, F# `GlobTests`, 600 s timeout** (Windows, twice on 14 December, `a5bc5a1c`, and 16 December, `a3bbf6e2`). A product fault: NUnit refuses a filter naming a test with a space, and SharpLsp then ran the whole project on all four frameworks, and that run never ended. Which unselected test hung is not known. The retry now runs the selected tests only ([TEST-FILTER-ESCAPE]). #705, #367.
- [x] **F# tests time out one after another: rename, folding, selection, workspace symbols** (Linux, 16 December, `097edbb8`). A product fault that v0.40.2 has too: a cancelled check could leave the compiler service holding its project lock, and every F# request waited until the host restarted the compiler after 120 s. A cancelled check now gives the lock back ([DIAG-ANALYSIS-CANCELLATION-LOCK]). #735.
- [x] **Profiler, "the profiler tells the truth about four sustained F# workloads"** (Windows, 15 December, `37d938b9`): a workload sampled at 44.1% measured 25.1%. Shares counted sampling ticks, and a busy machine ticks slower. They now count time. #477.
- [x] **First request after a compiler crash fails with `Broken pipe`** (Linux, 14 December, `a5bc5a1c`, and 8 December, `1b301c3c`). A product fault that v0.40.2 has too: only the idle ping, five seconds apart or more, noticed that a compiler had exited. Each request now checks first and connects to a new compiler ([SIDECAR-RECOVERY-EXITED]). Pinned by `the_first_request_after_a_crash_is_answered_by_a_new_compiler`.
- [x] **Debugging: a stop leaves a live session, and the tests after it cascade** (Windows and Linux, 15 December, `ea660b92`). A stop sent before VS Code had focused the stopped thread was lost. Fixed in `b60b89c0`.
- [x] **Test Explorer, "Debug shows each debugged test its output"** (Windows, 15 December, `ea660b92`). A retried run attached its host while the previous attempt's sessions were still ending. Fixed in `10c66820`. The session named "Debug test: Fails_OnPurpose" that the leak guard found once on Linux (`3c103cb6`) fits the same cause, which its log does not prove.
- [x] **Test listing: two names glued into one** (Windows, 14 December, `230df29f`). Parallel passes write to one output at once, so the listing now takes such a line apart. #722.
- [x] **Status lens shows an earlier result before any run** (Linux, 14 December, `230df29f`). Results outlived the solution they belonged to. Fixed in `85b82199`.
- [x] **Sidecar listed twice by the memory profiler** (Linux, 14 December, `a5bc5a1c`). The process list counted a thread as a process. Fixed in `85b82199`.
- [x] **F# → C# opens decompiled source while loading** (Linux, 15 December, `a62d1426`). Fixed in `9fa2d199`.
- [x] **Tutorial film: `MediaError 4`** (Windows, 15 December, `a62d1426`). One dropped request hid the film; it is now loaded again (`f3e4a71f`). The test still needs the live website.
- [x] **Profiler engine polls 1250 times in the last millisecond** (Linux, 14 December, `230df29f`). A wait under 1 ms rounded to none; it now rounds up.
- [x] **F# XML documentation cache empty right after a lookup** (Linux, 15 December, `9b5a90b2`). The cache was one static shared by every test, so another test's clear emptied it. Each workspace now owns its cache.
- [x] **Rider plugin: Maven Central answers 429** (Linux, 14 December, `b904b877`). The build leg now fetches the coverage agent with the rest of the cached dependencies (`85b82199`).

## Fixed after v0.41.1

- [x] **"real host serves 120-project lazy workspaceSymbols": the tree has no root** (Windows, 16 December, `5b6d1e57`). A product fault that v0.41.1 has too: a refresh delayed from the previous suite overtook the load 4 ms after it began, and the load then ended with nothing loaded. A load now ends with the newest answer ([SE-LOADING-FEEDBACK]). #739.
- [x] **Leak guard, PowerShell times out reading the process table** (Windows, 15 December, `f3e4a71f`). The guard started a PowerShell on every poll. It now asks only whether the listed processes still run, and reads the table again once they have ended ([DIST-CI-VSIX-LEAKS]).
- [x] **F# compiler over 4 GB in the diagnostics suites** (Linux, 16 December, `fd9684a9`). A product fault that v0.40.2 has too: FCS kept every replaced build that had a compiler error, 45 MB a solution switch ([SIDECAR-PROCESS-MEMORY]). #737.
- [x] **Async call stack shows only `LeafAsync`** (Windows, 16 December, `fd9684a9`). A product fault: one read of the awaiting caller stalled for 5.5 s, the debugger refused it, and SharpLsp took the refusal for "no caller" and cached it. It now reads again and never caches a refusal ([DEBUG-FEATURES-STACK-ASYNC]). #519 is the same symptom for F#.
- [x] **A half-typed package version is restored in the debounce test** (local, under load, 17 December). The test raced a 400 ms window against the machine; it now moves the clock itself ([SCRIPT-RELOAD]).

## Not flakes

These failed for a reason in their own commit, and the next commit passed: the `global.json` move (`e6f7d326`), the solution-load regression (`1b301c3c`), unfinished work in `9b5a90b2`, the `openArtifact` command list (`3c103cb6`), and lint, format or coverage gates.

## Slowest jobs

The slowest job sets the length of a run, about 32 minutes on 16 December (`a3bbf6e2`). Build started at 5.5 minutes and tests at 13.

"After" is the first run with the changes (`305fe2b1`, 16 December), where every job passed first time.

| Job | Minutes | After | What was done |
| --- | --- | --- | --- |
| Windows `realrepo-netfx-fsharp` | 19 | 10 | 10 of them were the hang fixed above (#705) |
| Windows `workspace` | 16.5 | 7 | SDK and NuGet suites (about 7 minutes) moved to `sdk-nuget` |
| Rust shards | 13–16 | 10–13.5 | Six shards instead of four |
| Windows `debug-tests` | 16 | 11 | Session and protocol suites moved to `debug-sessions` |
| Windows `profiler` | 15.6 | 10 | Memory suites (about 5 minutes) moved to `profiler-memory` |
| C# sidecar tests | 14 | 10.5 and 6 | Split into two halves by measured time |
| Linux build, first run of a pull request | 16 (7 with caches) | 7 | `main` now seeds the caches a new pull request starts from |
| Formal verification | 5 | 4 | Over 3 were dependency downloads, now cached; every build waits for this job |

- [x] Measure these again on the first run that has them.
- [x] Windows `diagnostics-sdk` was then the slowest job, at 14.7 minutes. Its lint suites (over 5 minutes) moved to `diagnostics-lint`.
- [x] The Gradle cache took 7.1 GB of the repository's 10 GB and evicted the others. It now holds downloads only ([DIST-CI-BUILD-CACHE]).

Measured cuts are tracked in #693.
