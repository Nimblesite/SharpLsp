# Performance Plan

Performance targets and benchmarking.

## Optimization

- [ ] Performance optimization pass (memory budgets, cache eviction, lazy loading)

## Progressive Solution Load ([PERF-PROGRESSIVE-LOAD])

GitHub #563. Opening a solution previously blocked until every project restored and
evaluated (30-110 s for TestFixtures.sln from the repo folder, and >10 GiB RSS abort on
104-project solutions), while the Solution Explorer sat behind a single spinner until all
of it ended ([SE-LOADING-FEEDBACK]). Solution loading now runs progressively in the
background with bounded concurrency, explorer read-ahead, live progress streaming, and a
responsive editor UI.

- [x] F# and C# sidecars open the configured (`csharp.solution_path`), remembered
      (`initializationOptions.solutionPath`), or user-picked solution directly without
      running a recursive folder glob over unrelated projects — `selected_solution_open.rs`,
      `progressive_load.rs`
- [x] Restore skips projects whose restore succeeded and whose inputs are unchanged: a
      digest of the graph's bytes and its restore output proves an SDK-evaluated graph
      current ([DIAG-RESTORE]) — `WorkspaceRestoreDigestTests`
- [x] Restore and F# project evaluation run with bounded concurrency (2–4 SDK restores /
      `SemaphoreSlim(clamp(cpu, 2, 4))` F# evaluations), keeping 100+ project RSS bounded —
      `WorkspaceRestoreConcurrencyTests`, `FSharpWorkspaceLoading.fs`
- [x] A failed Roslyn solution restore leaves independent projects available for semantic queries.
      Failed projects retain syntax features, and repaired projects rejoin on reopen —
      `WorkspaceRestoreGateTests`, `progressive_load_partial.rs`, `RestoreFailureClosure.lean`
- [x] Reuse one Roslyn BuildHost for mixed-solution C# roots that share an SDK pin,
      preserving F# ownership and avoiding watcher reloads — `WorkspaceManagerFSharpOwnershipTests.cs`,
      `progressive_load.rs`
- [x] Explorer read-ahead + coalescing off-loop worker (`explorer_cache.rs`,
      `workspace_symbols/worker.rs`) and off-loop compiler editor queries (`semantic/requests/editor.rs`)
      plus syntax F# outline while loading (`dispatch.rs`) keep the editor responsive during load
- [x] Sidecars stream per-project `restoring`/`loaded` steps (stamped with their open target
      and flushed before `workspace/open` answers) and the host emits terminal `ready`/`failed`
      via `sharplsp/loadProgress` — `load_progress_tests.rs`, `LoadProgressEndToEndTests.cs`
- [x] Solution Explorer renders progressive project nodes, per-project spinners, view-title
      progress bar, status bar progress, batched `projectDeps`, and prompt `Loading solution…`
      hover without sitting behind a solution-wide spinner ([SE-LOADING-FEEDBACK], [HOVER-ERRORS]) —
      `progressive-solution-load.test.ts`
- [x] One open per solution (redundant reopens of the already-held solution are skipped) and
      0 unrelated projects restored outside the selected solution — `progressive_load.rs`
- [x] Order the load: the project owning the active editor first, then its
      references, then the rest of the solution (follow-up optimization) —
      `ProjectLoadOrder.cs`, `ProjectLoadOrderTests.cs`, `FSharpWorkspaceLoading.fs`,
      `RoslynProjectLoading.cs`, `WorkspaceRestore.cs`, `ActiveProjectLoadOrder.lean`

### Progressive Load Benchmarks (macOS arm64, .NET SDK 11.0.100, net10.0)

| Fixture | Build / Run | Outline round trip | Full selected open | Peak RSS | Unrelated projects restored |
| --- | --- | ---: | ---: | ---: | ---: |
| 24 projects (12 F# + 12 C#) + 12 unrelated F# | Published v0.39.1 (cold) | 17.312 s | 22.437 s | — | 12 |
| 24 projects (12 F# + 12 C#) + 12 unrelated F# | Published v0.39.1 (warm) | 10.478 s | 16.081 s | — | 0 |
| 24 projects (12 F# + 12 C#) + 12 unrelated F# | Baseline `a0fafa2` (cold) | 13.455 s | 20.321 s | — | 12 |
| 24 projects (12 F# + 12 C#) + 12 unrelated F# | `#563` integrated (cold) | 0.391 s | 11.130 s | 1,793 MiB | 0 |
| 24 projects (12 F# + 12 C#) + 12 unrelated F# | `#563` integrated (warm) | 0.312 s | 7.769 s | 1,245 MiB | 0 |
| 104 projects (mixed) | Published v0.39.1 (cold) | aborted (no answer) | aborted at 25.230 s | >10 GiB (10,312 MiB) | — |
| 104 projects (mixed) | `#563` integrated (cold) | 0.770 s | 45.878 s | 1,942 MiB | 0 |
| 104 projects × 3 switches (1 host) | `#563` integrated | — | — | 1,620 MiB peak; settled 496→468→462 MiB | 0 |

A separate A/B run on the same 24-project fixture measured Roslyn ready at 15.65 s cold
and 8.62 s warm with one BuildHost per C# root, and at 11.57 s cold and 3.63 s warm
with one shared BuildHost. F# was the longest phase in both runs and varied between
runs, so these figures measure the Roslyn stage.

On an 80-project mixed fixture with 2,000 source files, the lazy Explorer project list
arrived in 2.36 s cold and 2.87 s warm. Both compilers were ready in 114.10 s cold and
52.49 s warm, compared with 282.00 s and 206.19 s on v0.39.1. Peak process-tree RSS
was 1,788 MiB cold and 1,120 MiB warm. No unrelated project restored, compared with
10 per run on v0.39.1. The old build never returned the Explorer tree during either
400 s run.

On a copy of the 45-project `DataProvider.sln`, the full Explorer tree returned in
12.96 s and all four F# projects loaded in 26.82 s. The C# sidecar reported the failed
`Nimblesite.Lql.Browser` and `Nimblesite.Reporting.Integration.Tests` restores separately.
The other 39 C# projects finished in 174.47 s, including time spent waiting for the
restore timeout. Peak process-tree RSS was 1,678 MiB.

The v0.40.0 release candidate was measured again on macOS arm64 with sidecars
built using the repository-pinned .NET SDK 10.0.404. On the 80-project fixture,
the lazy Explorer listed all projects in 2.59 s cold and 0.21 s warm, and both
compilers were ready in 42.56 s and 13.29 s. The slowest syntax request during
either load took 11.7 ms. Peak process-tree RSS was 2,108 MiB cold and 1,255 MiB
warm. All 80 selected projects restored and none of the 10 unrelated projects
restored.

On a fresh DataProvider copy, the lazy Explorer listed 45 projects in 0.16 s.
F# finished in 8.71 s and C# in 25.29 s, with all 45 projects loaded and peak
process-tree RSS of 1,536 MiB. The previous run with a shorter inactivity window
stopped before it saw C# completion.

## Latency Targets

- [x] Cold start < 3 seconds to first LSP response — `performance_budgets.rs` `hover_completion_and_memory_meet_their_budgets`: 1.4s to the `initialize` response, 1.5s to the first syntax answer (debug host)
- [x] Warm completion latency < 100ms p50, < 200ms p95 — same test: p50 3ms / p95 20ms on 1000 files, 21ms / 43ms on 600K lines, 26ms / 67ms on 2M lines
- [x] Hover latency < 150ms p50 — same test: p50 2.2ms / p95 2.8ms on 1000 files
- [x] Find references (1000-file solution) < 2 seconds — `navigation_latency.rs` `navigation_meets_its_latency_and_memory_budgets_on_a_thousand_files`: 1002 references in 184ms

## Memory Targets

- [x] Memory < 2GB Rust + < 3GB sidecar (600K LOC solution) — same test with `SHARPLSP_BENCH_FILES=1200 SHARPLSP_BENCH_LINES=500`: host 37MB, C# compiler 1080MB; on 2M lines 42MB and 2892MB against the 3GB / 5GB row (2026-11-16, macOS arm64)

## Hover Benchmarks

- [x] Benchmark hover latency on cold start (first hover after project load) — same test: 12ms on 1000 files, 31ms on 600K lines, 114ms on 2M lines
- [x] Benchmark hover latency on warm cache (repeated hover on same position) — same test: 1.4ms round trip; the memo hit itself is under 1ms (`semantic_memo_tests.rs`)
- [x] Benchmark hover latency on large solution (~2M LOC) — same test with `SHARPLSP_BENCH_FILES=4000 SHARPLSP_BENCH_LINES=500`: p50 4.8ms / p95 9.9ms
- [x] Validate tree-sitter pre-validation rejects non-symbol positions in <1ms — `handlers_tests.rs`, shared with [DEFINITION-PERFORMANCE]
- [x] Profile sidecar memory usage during sustained hover requests — same test: 400 un-memoized hovers across ten edits move the compiler 238MB → 257MB (2791MB → 2892MB on 2M lines), asserted under 200MB growth
