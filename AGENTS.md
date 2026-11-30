# AGENTS.md
<!-- agent-pmo:a72c926 -->

SharpLsp: an open-source, editor-agnostic .NET LSP (C# + F#) in Rust — the complete .NET experience in every editor. Stack: C#, Rust, TypeScript

# 🎯 Aims

1. **Fix the .NET developer experience.** Surpass Visual Studio, Rider and C# Dev Kit with no proprietary dependencies, licenses or lock-in
2. 🦔 **F# is first-class.** F# ahead of C# on every new feature; never the back seat

# 🔁 Workflow

- 🚫 **Sub agents are illegal.** Delegate only to `pi` sessions on GLM 5.4 (`zai/glm-5.4`) — you **own** their output
- 📋 **Plans (`docs/plans/`) are the backlog; GitHub issues track problems.** Check off plan items; delete a plan once complete
- 🔒 **Close an issue only after testing a published release** — never as you fix it
- ⛔️ **Never attribute a commit to yourself**: no `Co-Authored-By`, no agent name. *Never overridable*
- 🤝 **Coordinate via Too Many Cooks** or built-in messaging: lock files you edit; never edit another agent's locked file
- 🧠 **ALWAYS hunt memory leaks.** Constantly check the `sharplsp` process and its sidecars for runaway memory/CPU, and read their logs
- 🛑 **Never kill VS Code processes** (desktop or browser) — they're the user's
- 🙊 **Never ask the user questions**; use judgment
- ✂️ **Tight responses**, never a stream of messages; emoji marks a critical point

# 💻 Code

## 🧱 Invariants (Hard Rules)

- **No SharpLsp code is "legacy".** Code not matching the specs is deleted, never copied; move files, don't duplicate
- **Screens are 100% reactive**; extensions manage state with Signals
- ♻️ **Zero duplication.** Run Deslop (see *Duplication*) before adding code and after editing
- 💰 **Minimize GitHub Actions spend**
- 🛤️ **ALL PATH HANDLING IS CENTRALIZED IN ONE PLACE PER TIER, FOR EVERY OS, WITH ZERO DUPLICATION.** No OS-specific path logic anywhere else
- **One path module per tier** [SHARPLSP-ARCHITECTURE-PATHS]: `SharpLsp.Sidecar.Common.NativePaths`, `src/sharplsp/src/paths.rs`,
  `src/editors/vscode/src/paths.ts` own every path-string op (normalise, compare, key, case, resolve, split, extension, URI).
  Elsewhere *never* apply `System.IO.Path`, `std::path` string ops, `node:path`, `OrdinalIgnoreCase`,
  `ToUpperInvariant`/`ToLowerInvariant` or `OperatingSystem.IsWindows()` to a path
- **Functional style everywhere.** `Result<T,E>`/`Option<T>` (C#/F# nullability for `Option`), expressions over statements, `match`/`if let`, iterator chains, pure functions, early `?` returns
- **Anything that can throw or panic returns `Result<T,E>`** (`outcome` in .NET, with the exhaustion analyzer)
- 🌳 **Never regex, string-match, splice or concatenate code.** Use the real AST/CST
- **`allow(clippy::` needs a strong, documented reason**; remove existing ones
- 📏 **Files < 500 LOC. Functions < 20 LOC**
- Move shared code into shared crates/modules
- Sync dependency versions across `.github/workflows/ci*.yml` (reusable workflows — [DIST-CI-LAYOUT]) and `.devcontainer/Dockerfile`
- 🧰 **New LSP infrastructure goes in [lspkit](https://github.com/Nimblesite/lspkit).** Local duplicates (server loop, VFS, sidecar transport, diagnostics pipeline, TOML config, DAP glue) migrate onto `lspkit-*` one reviewable piece at a time; Roslyn and FCS engines stay. A PR adding duplicate scaffolding names the lspkit crate that should own it
- **Never copy from C# Dev Kit, Rider or Visual Studio** — public APIs and protocols only

## 🧪 Testing

- ⛔️ **Never delete failing tests or weaken assertions** to pass
- **100% coverage** and a high mutation score
- Heavy **spec-derived assertions**, not just coverage
- **2-3 user interactions per test, 3+ assertions each**
- **Add failing tests** for broken or missing functionality
- Ignore a test *only* for entirely missing functionality, with an issue filed
- Test against **real** .sln/.csproj/.fsproj files, not mocks

## 🐛 Bug Fix Process

1. Write a test that fails because of the bug; run it and confirm why
2. Fix the bug **without changing the test**; confirm it passes

## 🦀 Rust Quality Standards

- Run clippy and fmt routinely, fixing violations immediately; all lints at highest strictness (Cargo.toml `[lints]`)
- **`unsafe` and `unwrap()` are forbidden** (`unsafe_code = "deny"`)
- **No `panic!`, `todo!`, `unimplemented!`** — return `Result<T,E>` and use `?`

## 🟣 .NET Sidecar Quality Standards

- C# sidecar targets net10.0
- Nullable reference types everywhere (`<Nullable>enable</Nullable>`)
- No unjustified `#pragma warning disable`
- AOT-compatible MessagePack serialization
- 💥 **A sidecar crash never takes down the Rust host**

## 🧹 Duplication — [Deslop](https://deslop.live/docs/for-ai/) (MCP or CLI)

**CI ratchets duplication down**; *never* raise the threshold.

- **Before authoring** any function, method, class, helper, fixture or test setup → `find-similar`:
  `fused ≥ 0.85` or an `identical`/`nearly_identical` bucket → **reuse it**;
  `0.6 ≤ fused < 0.85` → read the canonical occurrence, bias toward reuse; below → proceed
- **After changing code** → `rescan`, `top-offenders`, `cluster-by-id` (`report-for-file`/`report-for-range` for one
  file or selection; `schema-doc` once per session)

## 🎨 Website and CSS

- **Minimize and consolidate CSS classes**; budget **2k LOC**
- Name classes after what the element *is*, not its section
- Docs, blogs etc. use "prose" classes
- Thorough pipeline tests, each in desktop landscape and phone portrait
- Avoid default LLM palettes such as purple

## 📜 Logging

**Structured loggers only**: `tracing` (Rust), Serilog (sidecars), channel logger (editors) — never `println!`, `Console.WriteLine`, `printfn`, `console.log`.

- ⛔️ **Never log PII, secrets or file contents** — only presence, URIs, ranges, lengths
- Structured fields, *never* interpolation: `{ method, uri, ms }`
- Log LSP request entry/exit, sidecar spawn/restart, workspace load, IPC round-trips. **No silent failures**
- Async sinks never block requests or the UI thread. VS Code: state-folder file + Output Channel

# 🌿 Git

- ⛔️ No new branches or worktrees unless the user or a skill asks
- 💾 Commit and push after each major change
- **One feature branch**; several open → merge them now
- 🚫 **Never push to `main`.** PR → `gh pr merge --auto --squash` → fix and push until green → delete the branch
- Branches: `feature/[ISSUE]-[slug]`, `fix/[ISSUE]-[slug]`, `chore/[slug]`, `release/[semver]`
- 📦 **Videos and files over 4 MB go in Git LFS**: rule in root `.gitattributes`, verify with `git lfs ls-files`; migrate committed ones with `git lfs migrate import --no-rewrite <path>`, *never* rewriting `main`. LFS workflows check out with `lfs: true`
- 🐞 File a bug issue for each release bug
- 🧠 Auto-memory is off: persistent rules land via a reviewed PR here

# 📚 Documentation

- `docs/specs/` — **specifications**, the source of truth for behavior, protocols and architecture: `[COMPONENT]-[FEATURE]-SPEC.md`
- `docs/plans/` — **implementation plans**, each ending in TODO checklists toward its spec: `[COMPONENT]-[FEATURE]-PLAN.md`

`docs/specs/SHARPLSP-SPEC.md` is the **full spec**. **Read the relevant spec before a feature**; update its plan's TODOs as you go.

Diagrams are **Mermaid**, except model design, which **must** use [typeDiagram](https://typediagram.dev/docs/language-reference.html) with type code generated *from* it.

## 🏷️ Spec IDs

Every spec section **must** have a hierarchical ID, `[GROUP-TOPIC]` or `[GROUP-TOPIC-DETAIL]`: uppercase, hyphenated, **never numbered**, same-group sections adjacent. Specs, plans, code and tests cross-reference IDs; implementing code and tests **cite them** (e.g. `// Implements [AUTH-TOKEN-VERIFY]`).

# 🏗️ Architecture

- **Tier 1 — Rust LSP Host**: LSP connection (JSON-RPC over stdio), VFS, incremental tree-sitter parsing (C# + F#), request routing, sidecar lifecycle
- **Tier 2 — C# Sidecar (Roslyn)**: long-running .NET process, MSBuildWorkspace, full Roslyn API (completions, diagnostics, refactorings, formatting)
- **Tier 3 — F# Sidecar (FCS)**: long-running .NET process, FSharpChecker, Fantomas, FSharpLint

**lspkit** (shared toolkit, owns the profiler code and spec) comes only as published crates/npm packages — *never* a submodule, path dependency or vendored source (`make _fetch-lspkit`, SHA256SUMS-pinned); SharpLsp only mounts the profiler ([PROFILER-SHARED-LIBRARY]). Release lspkit first, then bump here; file its bugs in [lspkit issues](https://github.com/Nimblesite/lspkit/issues)

IPC: MessagePack over named pipes (Windows) / Unix domain sockets (Linux, macOS), 4-byte LE length-prefix framing, <500us round-trip overhead.

## 🚦 Request Routing

| Category | Handler | Latency | Examples |
|----------|---------|---------|----------|
| Syntax-only | Rust (tree-sitter) | <5ms | documentSymbol, foldingRange, selectionRange |
| Semantic | Sidecar (Roslyn/FCS) | <200ms | completion, hover, definition, references, rename |
| Hybrid | Rust + Sidecar | <100ms | semanticTokens |
| Cached | Rust (salsa) | <1ms | Repeats for unchanged documents |

# 🔗 Critical Docs

- [LSP Specification 3.17](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/)
- [DAP Specification](https://microsoft.github.io/debug-adapter-protocol/specification)
- [Roslyn API Docs](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis)
- [FSharp.Compiler.Service](https://fsharp.github.io/fsharp-compiler-docs/)
- [tree-sitter](https://tree-sitter.github.io/tree-sitter/)
