# Lint-suppression audit

Every lint suppression in SharpLsp is either removed with the code fixed, or kept as `#[expect(lint, reason = "...")]` with a strong, specific reason ([SHARPLSP-LINTS-MEMORY-SAFETY], [`.agents/rules/rust.md`](../../.agents/rules/rust.md)).

- [x] Rust: `#[allow]` / `#[expect]` (143 at start → 0 hand-written `allow`; 6 non-test `expect` for upstream `lsp-types`/`lsp-server` APIs + 64 test-crate `expect`s, all justified)
- [ ] C#: `#pragma warning disable` (396), `[SuppressMessage]` (39), csproj `NoWarn`
- [x] F#: `#nowarn` (1 site audited and justified; 0 `.fsproj` `NoWarn`)
- [x] TypeScript: `eslint-disable` (6 → 3; remaining 3 audited and justified)

## C# log

- Non-test production code audited (2026-12-06, branch `factory-skills`):
  - `#pragma warning disable`: **1 → 0** hand-written (removed stale `CS0618` around `OpenAsync` in `src/sidecars/SharpLsp.Sidecar.CSharp/CSharpSidecar.cs:511` — `OpenAsync` is no longer `[Obsolete]`). Only generated `FixAllRules.g.cs` (`CS1591`) remains.
  - `[SuppressMessage]`: **9** total, all in `SharpLsp.Sidecar.Common`, all justified (8 `CA2000` ownership transfer via `Result`/factory with `try`/`catch` dispose on error in `IpcConnection.cs`, `ProcessContainment.cs`, `ParentProcessWatchdog.cs`; 1 `CA1819` in `Envelope.cs` for MessagePack `byte[]`).
  - `.csproj` `NoWarn`: **1** non-test (`SharpLsp.Sidecar.CSharp.csproj:23` `NU1903` for transitive MSBuild advisory GHSA-h4j7-5rxr-p4wc); test `.csproj` files carry `CA1707;CS1591`.
- Remaining for C#: test-project `#pragma warning disable` sites (~350+, test-only `CA2007`/`CA1515`/`RS1035`/`IDE0058`; all 38 stale `CS0618` `OpenAsync` blocks across 26 test files removed).

## Rust log

### Step 1 — inventory (2025-12-04, branch `fix/661-sidecar-memory-and-quiet-logs`)
- 143 sites in 71 files (`git grep` for `#[allow(`/`#![allow(`/`#[expect(`/`#![expect(`). 55 sites in 45 non-test files; 88 sites in 26 test files (`src/sharplsp/tests/**`, `*_tests.rs`).
- Already `expect(...)`: 78 (70 inner + 3 `dead_code` + 2 `mutable_key_type` + 2 `indexing_slicing` + 1 `unwrap_used` + 1 `expect_used`); remaining bare `#![allow(`: 4 (2 × `dead_code`, 2 × other). Most `#[expect(` lines are multi-line, so lint names are on the following line — audited per file.
- Non-test hot spots: `src/sharplsp/src/handlers.rs` (7), `main.rs` (4), `dispatch.rs` (4), `document_symbols.rs` (3), `code_actions.rs` (3), `workspace_symbol_query.rs` (2), then 39 files with 1 each.
- Test hot spots: `tests/nuget_vulnerability_fixes_e2e.rs` (7), `tests/nuget_vulnerability_e2e.rs` (7), `tests/e2e_modules/mod.rs` (7), `tests/nuget_vulnerability_regressions_e2e.rs` (6).
- Out of scope (not edited): `src/sharplsp/src/code_actions/rules_generated.rs` (generated), `tests/fixtures/`, `target/`.
- Lead note (claude-661-fix, TMC): lints stay `deny`; in my files use `drop(x)` not `let _ = x`, unused `Result` → `.unwrap_or_default()`, drop guards (`drop(g)`) after last use. No `unwrap()`/`expect()` in non-test code.

### Step 2 — `src/sharplsp/src/handlers.rs` (7 sites)
- src/sharplsp/src/handlers.rs:24,45,65,85,110,121,138 `clippy::mutable_key_type` → KEPT (reason: all 7 are `trees: &HashMap<lsp_types::Uri, Tree>` params. Verified in lsp-types 0.97.0 `src/uri.rs`: `PartialEq`/`Hash` for `Uri` are manual and use `as_str()` only; the only interior mutability is `fluent_uri 0.1.4` `AuthData.start: Cell<NonZeroU32>` (a cached host offset, `internal.rs:231`), which never takes part in hashing. Clippy's check is structural, so it cannot see this. A newtype over `Uri` would still be flagged. Only real fix = re-key the tree store (`main.rs:500`) by `String`/`str`, touching 12 signature sites in 4 files (`main.rs`, `dispatch.rs`, `handlers.rs`, `notifications.rs`) + 3 test files — a design change for the lead, not a lint fix. Reasons rewritten from "Hash/Eq use string repr only" to state the exact `Cell` and `as_str()` facts; `cargo fmt` + `cargo clippy -p sharplsp --all-targets` clean.)
- Note: all 16 `clippy::mutable_key_type` sites in the crate (8 files) share this single cause; deleting them all is one store re-key.

### Step 3 — `src/sharplsp/src/main.rs` (4 sites; 3 done, 1 queued)
- src/sharplsp/src/main.rs:93 `clippy::as_conversions` → KEPT (reason: `lsp_server::ErrorCode` → `i32`. Verified lsp-server 0.10.0 `src/msg.rs:110`: `#[repr(i32)]` enum with no `as_i32`/`From<ErrorCode> for i32`; the crate itself casts `ErrorCode::X as i32` (`lib.rs:171`, `req_queue.rs:46`). An exhaustive `match` would duplicate the upstream discriminants. Reason text tightened to cite this.)
- src/sharplsp/src/main.rs:200 `deprecated` → KEPT (reason: `InitializeParams.root_uri` is `#[deprecated]` in lsp-types 0.97.0 `lib.rs:965` but LSP 3.17 still defines it; the server must read it when `workspaceFolders` is absent. Only way to honour the spec. Reason tightened to say so; stays scoped to the fallback closure.)
- src/sharplsp/src/main.rs:488 `clippy::mutable_key_type` (`main_loop`, owns `let mut trees: HashMap<Uri, Tree>`) → KEPT (same cause as handlers.rs; reason aligned). Also fixed attribute placement: `#[expect]` sat *before* the doc comment; now doc comment first.
- src/sharplsp/src/main.rs:172 `clippy::too_many_lines` on `run_server` (lines 176–369, ~194 lines) → NOT a strong reason ("one linear sequence"). TO REMOVE in step 4 by splitting into named phases, keeping `run_server` a short ordered list of calls: `initialize_connection` (177–190), `resolve_workspace_root` (192–208, keeps the `deprecated` expect), `load_configuration` (210–235), `start_sidecars` (243–262), `start_diagnostic_pumps` (264–281), `open_workspaces` (293–317), then services + main loop + shutdown (319–369). Watch `clippy::too_many_arguments` (bundle in a context struct).
- `cargo fmt` + `cargo clippy -p sharplsp --all-targets` clean after the 3 edits.
- LEAD (claude-661-lead, was claude-661-fix): report to `claude-661-lead`. main.rs `as_conversions` + `deprecated` KEPT accepted. **All 16 `mutable_key_type` expects are duplication, NOT accepted**: do the re-key — one `Trees` struct (`HashMap<String, Tree>` keyed by `uri.as_str()`, get/insert/remove by `&Uri`), delete all 16. `run_server` split: approved.

### Step 4 — `src/sharplsp/src/main.rs`: `too_many_lines` removed
- src/sharplsp/src/main.rs:172 `clippy::too_many_lines` on `run_server` (191 lines) → REMOVED (fix: `run_server` is now a 61-line ordered list of phase calls, each its own function: `initialize_connection`, `resolve_workspace_root` (keeps the `deprecated` expect), `load_configuration` + `SessionConfig` (root, fallback root, configuration, applied config), `enabled_sidecar`, `start_diagnostic_pumps`, `open_workspaces` + `start_eager_opens`, `start_host_services`, `watch_workspace_folders`, `shutdown_host`; shared borrows bundled in `HostHandles` (runtime, vfs, sender, both sidecars) so no helper exceeds clippy's argument limit. Behaviour and call order unchanged, incl. `[csharp, fsharp]` for `state::initialize` vs `[fsharp, csharp]` for `events::start`. Added `ClientCapabilities` and `Path` imports; `HostHandles` fields documented (`missing_docs` is deny).)
- `cargo fmt` + `cargo clippy -p sharplsp --all-targets` clean. main.rs suppressions: 4 → 3 (all KEPT-accepted by lead).
- Follow-up for lead: main.rs is 718 lines (> 500 LOC rule); the 11 start-up helpers (lines ~237–500) are self-contained and could move to a `startup.rs` module.
- Next per lead: `Trees` re-key (string-keyed tree store behind one struct) to delete all 16 `mutable_key_type` expects across 8 files.

### Step 5 — `Trees` re-key (lead order): inventory of the 16 `mutable_key_type` sites
- Two distinct causes: (a) tree store `HashMap<Uri, Tree>` — 14 sites: `handlers.rs` ×7, `dispatch.rs` ×2, `main.rs` ×1 (`main_loop`), `notifications.rs` ×1 (`reparse`), `handlers_tests.rs` ×2, `semantic_tokens_tests.rs` ×1 → all removed by one `Trees` struct (`tree_sitter_parse.rs`) keyed by `uri.as_str()` with `get/insert/remove(&Uri)`; (b) `WorkspaceEdit.changes: HashMap<Uri, Vec<TextEdit>>` — 2 sites: `code_actions.rs:311`, `code_actions/tests.rs:108` → KEPT (the key type is fixed by the external lsp-types `WorkspaceEdit` field; a string-keyed map cannot be stored there).
- Store ops in use: `get` (handlers ×3), `insert` (notifications `reparse`), `remove` (notifications didClose + failed reparse), construction `HashMap::new()` (main, tests) and `HashMap::from([(uri, tree)])` (tests). No iteration/len/retain anywhere → `Trees` = `new`/`default`/`get`/`insert`/`remove` + `FromIterator<(Uri, Tree)>`.
- `src/sharplsp/src/tree_sitter_parse.rs` → added `Trees` (`HashMap<String, Tree>` keyed by `uri.as_str()`; `new`/`Default`/`get`/`insert`/`remove` taking `&Uri`, `FromIterator<(Uri, Tree)>` for tests) + unit test `trees_are_keyed_by_uri_string_and_return_replaced_trees` (6 assertions).
- REMOVED (14): `handlers.rs` ×7 (also −21 lines of attribute noise), `dispatch.rs` ×2, `main.rs` ×1 (`main_loop`), `notifications.rs` ×1 (`reparse`), `handlers_tests.rs` ×2, `semantic_tokens_tests.rs` ×1. Store params are now `&Trees`/`&mut Trees`; `reparse` inserts by `&Uri` (no `uri.clone()`); tests build `Trees::from_iter([(uri, tree)])`. Unused imports dropped (`HashMap`, `Tree`, `Uri`).
- KEPT (2, external type): `code_actions.rs:311`, `code_actions/tests.rs:108` — `WorkspaceEdit.changes` is `HashMap<Uri, Vec<TextEdit>>` in lsp-types; the map is stored into that field, so its key type cannot change.
- `cargo fmt` + `cargo clippy -p sharplsp --all-targets` clean. Affected tests pass: `tree_sitter_parse::tests::trees_are_keyed…`, `semantic_tokens::tests::closing_a_document…`, `handlers::tests::…` (2). Crate total suppressions 143 → 128.
- LEAD: `run_server` split accepted; next move start-up phase fns + `SessionConfig`/`HostHandles` into new `startup.rs` so main.rs < 500 LOC (move, not copy).

### Step 6 — `startup.rs` (lead)
- Start-up and shutdown phases moved (not copied) from `main.rs` to `src/sharplsp/src/startup.rs`: main.rs 712 → 396 lines, startup.rs 336. Explicit imports; helpers only `startup` uses are private. Clippy clean; 444 bin tests pass.
- Pi paused: `zai/glm-5.4` and `kimi-coding/k3.1-pro` both out of quota (429); the lead continues the audit.

### Step 7 — lead: test-code config, dead formatting module
- `clippy.toml`: `allow-{expect,indexing-slicing,panic,unwrap}-in-tests` — one documented setting replaces 108 copied `#[expect]`s in `#[cfg(test)]` modules and `#[test]` fns. Production code stays denied; integration-crate helpers outside `#[test]` keep their crate-level expects.
- `src/sharplsp/src/formatting.rs` `#![allow(dead_code)]` → REMOVED by deleting the dead module and its never-enabled `formatting` feature (dead code is deleted, not suppressed).
- Remaining (to do): `dispatch.rs` `too_many_arguments` + `too_many_lines` (weak reasons → request-context struct + per-area sub-dispatchers); `tests/e2e_modules/mod.rs` `allow(dead_code)` "future tests" and `allow(too_many_lines)`; `needless_pass_by_value` test helpers; `unused_results` in test crates; C#/F# dead formatting stack (`FormattingResolver`, sidecar handlers, `[ExcludeFromCodeCoverage]`).

### Step 8 — lead: `dispatch.rs`
- `too_many_arguments` + `too_many_lines` on `handle_request` → REMOVED (fix: one `RequestContext` replaces 8 parameters; the 175-line match is four routers — syntax, semantic, hierarchy, workspace — chained by handing the request on, then custom routes in `dispatch/custom.rs`; telemetry wrapping moved into `dispatch::answer`). 961/961 sharplsp tests pass.

### Step 9 — lead: e2e harness
- `tests/e2e_modules/mod.rs` `allow(dead_code)` "future tests" → REMOVED: dead fixture paths and positions deleted, drop-guard `TempDir` fields named `_tmp`, the Linux-only `Barrier::source` gated to Linux.
- `needless_pass_by_value` → REMOVED: helpers move their JSON into the message (`with_member`), take `&str` for borrowed URIs and `&Value` for retried pull params; `NoSidecarResult` is `Copy`.
- `too_many_lines` `allow` → `expect`, reason cites the repo's long use-case test policy.

### Step 10 — final Rust inventory (2026-12-06, branch `factory-skills`)
- `#[allow]` / `#![allow]` in hand-written Rust: **0** (only generated `src/sharplsp/src/code_actions/rules_generated.rs` carries `#![allow]`).
- Non-test `#[expect]` in `src/sharplsp/src/`: **6** total, all unavoidable upstream `lsp-types`/`lsp-server` constraints:
  - `code_actions.rs:310` (`mutable_key_type`: `WorkspaceEdit::changes: HashMap<Uri, _>`).
  - `document_symbols.rs:95`, `syntax.rs:103` (`deprecated`: required `DocumentSymbol::deprecated` field).
  - `document_symbols.rs:139`, `workspace_symbol_query.rs:106` (`deprecated`: LSP 3.17 `SymbolInformation` response type).
  - `startup.rs:46` (`deprecated`: LSP 3.17 `InitializeParams.root_uri` fallback).
  - `main.rs:90` (`as_conversions`: `lsp_server::ErrorCode` `#[repr(i32)]` has no `From`/`as_i32`).
- Test-only `#[expect]`: 18 in `src/sharplsp/src/**` test modules (`panic_in_result_fn`, `mutable_key_type`, `unused_results`) + 46 in `src/sharplsp/tests/**` integration crates (`unwrap_used`/`expect_used`/`indexing_slicing`/`unused_results`/`dead_code` on shared harness modules outside `#[test]` fns). Every site has an explicit `reason`.

## F# log

- Total `#nowarn`: 1 (`src/sidecars/SharpLsp.Sidecar.FSharp/FSharpConversionFixes.fs:10`, `#nowarn "57"`). Total `.fsproj` `NoWarn`: 0.
- `FSharpConversionFixes.fs:10` → KEPT (reason: `TypeMismatchDiagnosticExtendedData` is FCS's only structured source of FS0001 expected/actual types and is marked experimental (`FS0057`); the only alternative is parsing localized prose messages, which violates the AST/typed-data rule).

## TypeScript log

- Starting inventory: 6 `eslint-disable` sites across `src/editors/vscode/src/`.
- REMOVED (3):
  - `src/editors/vscode/src/test/suite/netfx-msbuild-kit.ts:42` (`@typescript-eslint/no-deprecated`): deleted duplicate `XMLBuilder` instance and imported shared `projectBuilder` from `./dotnet-project-kit`.
  - Consolidated 3 repeated `fast-xml-parser` `no-unsafe-assignment`/`no-unsafe-return` disables (`dependencies.ts:81`, `test-coverage.ts:159`, `test-trx.ts:168`) into 1 typed parser wrapper `src/editors/vscode/src/xml-parse.ts` (`TypedXmlParser<T>`).
- KEPT (3):
  - `src/editors/vscode/src/xml-parse.ts:16` (`@typescript-eslint/no-unsafe-return`): `fast-xml-parser` types `XMLParser.parse()` as `any` and `consistent-type-assertions` forbids `as`.
  - `src/editors/vscode/src/test-profiles.ts:45` (`@typescript-eslint/require-await`): VS Code `loadDetailedCoverage` requires a `Thenable` return while `promise-function-async` forbids non-`async` `Promise.resolve(...)`.
  - `src/editors/vscode/src/test/suite/dotnet-project-kit.ts:168` (`@typescript-eslint/no-deprecated`): `XMLBuilder` in `fast-xml-parser` 5 is deprecated in favor of a brand-new package; kept for fixture XML serialization without adding a new dependency.
