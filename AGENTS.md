# AGENTS.md
<!-- agent-pmo:a72c926 -->

SharpLsp: an open-source, editor-agnostic .NET LSP (C# + F#) in Rust — the complete .NET experience in every editor. Stack: C#, Rust, TypeScript

If you ***can*** use formal verification, you ***must*** use formal verification. Formal verificationmaxxing all the way

# 🎯 Aims

1. **Fix the .NET developer experience.** Surpass Visual Studio, Rider and C# Dev Kit with no proprietary dependencies, licenses or lock-in
2. 🦔 **F# is first-class.** F# ahead of C# on every new feature; never the back seat
3. 📐 **Formal guarantees for everyone's C# and F#** [VERIFY-GENERIC]: one GENERIC UI for easily adding formal guarantees and proofs to C# and F# code. **LeanTesting, Muro and Osprey get EQUAL TREATMENT and are only the beginning** (Coq is next, more follow). It **favours none**: no preselected, recommended or hardcoded verifier; editor code never names one

# 📈 Quality mandate
- 🎯 **Every session leaves the software better than it found it.** Leaner code: dead and duplicated code gone, static analysis one notch stricter, code reshaped to match this file's rules, tools and packages current. Faster and cheaper: profiled hot paths, shorter CI runs, smaller cloud, Supabase, GitHub and AI bills
- 🧪 **Prove it, finish it, ship it clearly.** More coverage, a higher mutation score from extra assertions and input permutations, formal verification ratcheted up wherever it reaches; unfinished work completed; UI/UX defects fixed; specs, plans, tests, code and docs agreeing with each other; user sentiment in GitHub issues answered; website docs simpler and clearer with sharper messaging, SEO tuned to Google Trends and page metadata kept current

# 🔁 Workflow

- 🏷️ **TMC names = repo + harness + number** (`SharpLspClaude1`, `SharpLspCodex1`, `SharpLspPi1`): anyone reading TMC must see which repo and which harness an agent is. Register under that name; ❌ names without both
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

- ⛔️ **Legacy code is ILLEGAL, and so is building on it**. Legacy = **SharpLsp functionality or logic that was decided against at some point**: it does not match the specs, survives only for backwards compatibility, or is superseded by a newer path. It is deleted on sight, and deleting a flag deletes the legacy code behind it, *never* leaves it switched on. Formats and tools .NET users have today (`.sln`, MVC Razor, `packages.config`) are **not** legacy; never call them that. An agent that finds legacy code under the change it is making replaces or deletes that code FIRST, in the same change; it never adds a feature, fix, test or caller on top of it. Never copy it, wrap it, adapt to it or route around it [SHARPLSP-ARCHITECTURE-NO-LEGACY]. Move files, don't duplicate
- **Screens are 100% reactive**; extensions manage state with Signals
- ⛔️ **Global state is ILLEGAL** [SHARPLSP-ARCHITECTURE-STATE]: no mutable or lazily filled static, module variable, thread-local or ambient. Every piece of state is a signal in the tier's ONE root (`HostState`, `App`, `SidecarState`), built by the entry point and passed down. Caches are state. CI fails on a new global; *never* serialise tests or add an allowance to get past it
- ⛔️ **Feature flags are ILLEGAL; config is fine** [SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS]: Configuration that lets a user turn something **off** is 👍. A flag that keeps **backwards compatibility or legacy behaviour** alive is ❌: burn it with max prejudice, along with the old path, alias, shim or migration it guards. There is no backwards compatibility. Mechanically: no cargo `[features]`, `optional = true`, `#[cfg(feature = …)]`, `--features`/`--all-features`, `#if` build symbol or runtime toggle that decides whether code exists; every module is compiled in and always on. ⚡ **Breaking the build is MANDATED**: change the code outright, let the compiler find every caller, fix them all in the same change. **Never** add a flag, shim or alias to keep things compiling
- ⛔️ **"Experimental" is BANNED** [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL]: never call a feature, setting, command or API of ours experimental, or any synonym (beta, preview, unstable, work in progress), in code, UI, specs, plans, docs or PRs. **It works, or it does not go into the PR.** Only exempt: the LSP protocol's own `experimental` capability field
- 📏 Area rules live in [`.agents/rules/`](.agents/rules/) (Rust, .NET sidecars, VS Code, website, logging, Deslop, docs) — every agent reads the ones for the files it touches
- ♻️ **Zero duplication.** Run Deslop ([`.agents/rules/duplication.md`](.agents/rules/duplication.md)) before adding code and after editing
- 💰 **Minimize GitHub Actions spend**
- 🛤️ **ALL PATH HANDLING IS CENTRALIZED IN ONE PLACE PER TIER, FOR EVERY OS, WITH ZERO DUPLICATION.** No OS-specific path logic anywhere else
- **One path module per tier** [SHARPLSP-ARCHITECTURE-PATHS]: `SharpLsp.Sidecar.Common.NativePaths`, `src/sharplsp/src/paths.rs`,
  `src/editors/vscode/src/paths.ts` own every path-string op (normalise, compare, key, case, resolve, split, extension, URI).
  Elsewhere *never* apply `System.IO.Path`, `std::path` string ops, `node:path`, `OrdinalIgnoreCase`,
  `ToUpperInvariant`/`ToLowerInvariant` or `OperatingSystem.IsWindows()` to a path
- ⚡ **Cache with salsa.** Every derived host result (parses, symbols, semantic answers) is a salsa query invalidated by its inputs — no ad-hoc caches, no recomputing unchanged work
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

- ⛔️ **No half-baked features** [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED]: a feature is finished and proven, or it is **not in the PR**. No stub, no dead button, no setting that does nothing, no "follow-up". This binds **new features and the UI exactly as it binds the core**. For **every workflow** the feature has, before it is committed:
  - 🎂 **Caked in assertions**: every step asserts all visible state (result, UI text, icons, enablement, files on disk, diagnostics, messages sent), not one happy-path check
  - 🔀 **Caked in input permutations**: every input and setting, F# and C#, valid, empty, malformed, missing tool, untrusted workspace, cancelled, stale, repeated, symlinked and non-ASCII paths, each OS
  - 📐 **Formally verified**: its state machines, ordering, bounds and parsing rules are proved, by Kani on the shipped Rust or by a model in `src/proofs` whose printed table a test replays on the shipped code. **UI state counts**: what a view shows for each state is a function, so prove it
  - 🖥️ **UI is driven end to end** as a user drives it, in a real editor: every command, menu, button, prompt, dismissal and error path
- ⛔️ **Never delete failing tests or weaken assertions** to pass
- **100% coverage** and a high mutation score
- Heavy **spec-derived assertions**, not just coverage
- **2-3 user interactions per test, 3+ assertions each**
- **Add failing tests** for broken or missing functionality
- Ignore a test *only* for entirely missing functionality, with an issue filed
- Test against **real** .sln/.csproj/.fsproj files, not mocks

## 🧯 No fake proofs, no overfitting [VERIFY-PROOF-GUARD]

- 📐 **A proof covers shipped code or it is deleted.** What is shown about a hand-written copy or model counts for nothing until a test replays the model's printed cases on the shipped function. ❌ relabel a fake ("a model", "a sketch"): delete it and every claim that rests on it
- 🧪 ❌ a test that cannot fail: `assert.ok(true)`, a swallowed error, an expected value computed by the code under test
- 🥇 ❌ a golden recorded from our own output and presented as upstream truth (Roslyn's, FCS's, MSBuild's): say where each expected value comes from
- 🎯 ❌ behaviour keyed on a name, a literal or a test input to make a check pass: fix the rule, not the case
- 🚦 **CI fails on each**: `src/build/ci/proof-guard.sh` (a proof file nothing ties to shipped code, a document that claims a proof and names no proof file), `proof-guard/Audit.lean` and `cargo kani list` (what each proof rests on and whether it is about the code), and the ESLint rule `no-hollow-assertion`. ❌ a line in `src/build/ci/proof-guard/allow.txt` to keep a real claim. A fake got through → plant it in the guard's test first

## 🐛 Bug Fix Process

1. Write a test that fails because of the bug; run it and confirm why
2. Fix the bug **without changing the test**; confirm it passes

# 🌿 Git

- ⛔️ No new branches or worktrees unless the user or a skill asks
- 💾 Commit and push after each major change
- **One feature branch**; several open → merge them now
- 🚫 **Never push to `main`.** PR → `gh pr merge --auto --squash` → fix and push until green → delete the branch
- Branches: `feature/[ISSUE]-[slug]`, `fix/[ISSUE]-[slug]`, `chore/[slug]`, `release/[semver]`
- 📦 **Videos and files over 4 MB go in Git LFS**: rule in root `.gitattributes`, verify with `git lfs ls-files`; migrate committed ones with `git lfs migrate import --no-rewrite <path>`, *never* rewriting `main`. LFS workflows check out with `lfs: true`
- 🐞 File a bug issue for each release bug
- 🚫 **Auto memory is ILLEGAL** (`autoMemoryEnabled: false`, never re-enable it). Persistent rules land only via a reviewed PR to this file or `.agents/rules/`

# 📚 Specs

`docs/specs/` is the source of truth; `docs/plans/` the backlog. **Read the relevant spec before a feature**, tick its plan as you go, and cite spec IDs in implementing code and tests (`// Implements [AUTH-TOKEN-VERIFY]`). Details: [`.agents/rules/docs.md`](.agents/rules/docs.md)

# 🏗️ Architecture

- **Tier 1 — Rust LSP Host**: LSP connection (JSON-RPC over stdio), VFS, incremental tree-sitter parsing (C# + F#), request routing, sidecar lifecycle
- **Tier 2 — C# Sidecar (Roslyn)**: long-running .NET process, MSBuildWorkspace, full Roslyn API (completions, diagnostics, refactorings, formatting)
- **Tier 3 — F# Sidecar (FCS)**: long-running .NET process, FSharpChecker, Fantomas, FSharpLint

**lspkit** (language-agnostic toolkit, owns the profiler core and UI) comes only as published crates/npm packages — *never* a submodule, path dependency, downloaded release asset or vendored source. The .NET profiler adapter and engine are SharpLsp's own (`profiler::dotnet`, `SharpLsp.Profiler.Engine`) ([PROFILER-SHARED-LIBRARY]). 🛑 lspkit adds **no new packages** ([SHARPLSP-ARCHITECTURE-NO-NEW-PACKAGES]): new functionality is a module of an existing crate or npm package — the verification engine is `lspkit_server::verify`, its UI is `@nimblesite/lsp-profiler-ui`'s `verify` export. Release lspkit first, then bump here; file its bugs in [lspkit issues](https://github.com/Nimblesite/lspkit/issues)

IPC: MessagePack over named pipes (Windows) / Unix domain sockets (Linux, macOS), 4-byte LE length-prefix framing, <500us round-trip overhead.

# 🔗 Critical Docs

- [LSP Specification 3.17](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/)
- [DAP Specification](https://microsoft.github.io/debug-adapter-protocol/specification)
- [Roslyn API Docs](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis)
- [FSharp.Compiler.Service](https://fsharp.github.io/fsharp-compiler-docs/)
- [tree-sitter](https://tree-sitter.github.io/tree-sitter/)
