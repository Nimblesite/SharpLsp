# Potential allocators for Nimblesite Rust apps

2026-12-04. Covers which allocator each Nimblesite Rust app uses, what authorities recommend, known mimalloc bugs, and a policy.

## What the authorities say

- **Rust std docs**, [`std::alloc::System`](https://doc.rust-lang.org/std/alloc/struct.System.html): "The default memory allocator provided by the operating system… Currently the default global allocator is unspecified. Libraries, however, like cdylibs and staticlibs are guaranteed to use the System by default."
- **Rust 1.32 release** ([blog, 2019](https://blog.rust-lang.org/2019/01/17/Rust-1.32.0/)): "jemalloc is removed by default… We chose to use jemalloc instead of the system allocator, because it often improved performance." Since then, using another allocator is opt-in.
- **The Rust Performance Book**, by Nicholas Nethercote ([Alternative Allocators](https://nnethercote.github.io/perf-book/build-configuration.html#alternative-allocators)): "large improvements in runtime speed and large reductions in memory usage have been seen in practice. The effect will also vary across platforms… [it] is also likely to increase binary size and compile times." It names jemalloc ("popular… for Linux and Mac") and mimalloc ("works on many platforms").
- **mimalloc upstream** ([environment docs](https://microsoft.github.io/mimalloc/environment.html)): v3 returns freed memory to the OS after a 1000 ms purge delay. `MIMALLOC_PURGE_DELAY=0` returns it immediately, at some speed cost. Memory the process holds (RSS) is not the same as memory the program is using (live heap).

**Consensus:** stay on the system allocator by default. Switch only when measurements of your own workload show a gain.

## Who switches, and why

| Project | Allocator | Source |
|---|---|---|
| rustc | jemalloc on the official Linux dist build. The build config's own default is `system` | [bootstrap.example.toml](https://github.com/rust-lang/rust/blob/master/bootstrap.example.toml), [dist Dockerfile](https://github.com/rust-lang/rust/blob/master/src/ci/docker/host-x86_64/dist-x86_64-linux/Dockerfile) |
| ripgrep | System, except jemalloc on musl builds: "glibc's allocator… is pretty good", musl's "appears to be substantially worse" | [main.rs](https://github.com/BurntSushi/ripgrep/blob/master/crates/core/main.rs) |
| Ruff | mimalloc on Windows, jemalloc elsewhere | [main.rs](https://github.com/astral-sh/ruff/blob/main/crates/ruff/src/main.rs) |
| uv | Behind the `performance-memory-allocator` feature | [uv.rs](https://github.com/astral-sh/uv/blob/main/crates/uv/src/bin/uv.rs) |
| TiKV | jemalloc feature | [Cargo.toml](https://github.com/tikv/tikv/blob/master/Cargo.toml) |

No census exists of how many Rust apps switch.

## Nimblesite inventory

| Repo | Allocator |
|---|---|
| Deslop (`deslop-lsp`) | `mimalloc =0.1.52` with the `v2` feature, which bundles upstream **2.3.2** |
| tsrs | `mimalloc-safe 0.1.69` (locked) with the `v3` and `no_thp` features, which bundles upstream **3.6.0** |
| SharpLsp, lspkit, and every other repo | System |

The two repos that use mimalloc differ in wrapper crate, upstream line and pinning. No repo uses jemalloc.

**Latest releases:**
- `mimalloc` 0.1.52 bundles upstream 3.3.2 by default, or 2.3.2 with `v2`.
- `mimalloc-safe` 0.2.0 bundles upstream 3.7.2 with `v3`. Without `v3` it falls back to 2.5.3.

## mimalloc bugs that matter

| Issue | What it is | Status |
|---|---|---|
| [#1117](https://github.com/microsoft/mimalloc/issues/1117) | v2.2.2–2.5.2 can hold memory freed from other threads, up to about threads × 100 × block size | Closed. v3 avoids it; a v3 edge case was fixed in 3.7.0. **Deslop's 2.3.2 is affected** |
| [#1111](https://github.com/microsoft/mimalloc/issues/1111) | v2.2.4 reaches a much higher peak RSS than v3, jemalloc or glibc | Open |
| [#1364](https://github.com/microsoft/mimalloc/issues/1364) | v3.2.6–3.4.5 retains memory freed from other threads (1.8 GiB instead of 437 MiB) | Fixed in 3.5.1 |
| [#1422](https://github.com/microsoft/mimalloc/issues/1422) | v3.5.4: an idle process keeps arena memory | Fixed in 3.6.0 |
| [#1282](https://github.com/microsoft/mimalloc/issues/1282) | v3.3.x transparent huge pages raise idle RSS by about 81% | Closed. Turning huge pages off (`no_thp` / `MIMALLOC_ALLOW_THP=0`) avoids it |
| [#1014](https://github.com/microsoft/mimalloc/issues/1014) | v3 memory regressions in Bun | Open. v3 is no panacea |
| [#1327](https://github.com/microsoft/mimalloc/issues/1327), [#1306](https://github.com/microsoft/mimalloc/issues/1306) | macOS thread-local storage and thread-exit crashes | Fixed in 3.4.4 |
| [#1377](https://github.com/microsoft/mimalloc/issues/1377) | Hangs when a Windows process or thread exits | Fixed in 3.6.0 |
| [mimalloc_rust#141](https://github.com/purpleprotocol/mimalloc_rust/issues/141) | Linux RSS stays high unless `MIMALLOC_PURGE_DELAY=0` | Open |

## SharpLsp #661

Unrelated. [#661](https://github.com/Nimblesite/SharpLsp/issues/661) is memory held by the C# sidecar, a separate .NET process: 38,016 duplicated Roslyn `MetadataReader`s. A Rust `#[global_allocator]` can't touch .NET allocations, and SharpLsp's host already uses System.

## Policy

1. **Default:** System. Never add an allocator to a library, and never add one to fix #661.
2. **When measurements justify a switch:** use exactly one allocator, set only in the final binary:
   ```toml
   mimalloc-safe = { version = "=0.2.0", default-features = false, features = ["v3"] }
   ```
   Add `no_thp` only for Linux servers where RSS matters, after an A/B test.
3. **Deslop:** move off v2.3.2 (#1117). Before choosing, A/B three builds on a real LSP session: System, current v2, and v3.7.2. Measure live heap, RSS after the session goes idle, and thread count. If live heap grows, the bug is in Deslop's code, not the allocator.
4. **tsrs:** bump 0.1.69 → `=0.2.0`. That moves it to upstream 3.7.2, which adds the v3 fix from #1117 and the macOS exit fix.

## Profiling

- **mimalloc v3.7.2** has a built-in pprof profiler ([docs](https://github.com/microsoft/mimalloc#profiling)):
  ```sh
  MIMALLOC_PROFILE=/tmp/heap MIMALLOC_PROFILE_TIME_INTERVAL=30 /path/to/binary
  pprof -http=:8080 /path/to/binary /tmp/heap.*.pb
  ```
  - A flat profile while RSS stays high points to the allocator holding memory.
  - A growing profile points to a real leak in the program.
- **jemalloc**, for a diagnostic build only: use `tikv-jemallocator =0.7.0` with the `profiling` feature, plus `jemalloc_pprof =0.9.0`, as in ["A tale of two lengths"](https://cetra3.github.io/blog/a-tale-of-two-lengths/#profiling-with-jemalloc-pprof).
- **#661:** use the .NET tools (the `lsp-profiler-dotnet-engine` snapshot, GC dumps). Rust profilers can't see inside the sidecar.
