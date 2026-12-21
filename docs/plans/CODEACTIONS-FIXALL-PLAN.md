# CODEACTIONS-FIXALL-PLAN

Implementation plan for [CODEACTIONS-FIXALL-SPEC](../specs/CODEACTIONS-FIXALL-SPEC.md).
Bug: GitHub #577. F# lands before C# in every phase.

## Phase 1: Model And Rule Table (P0)

Implements [FIXALL-MODEL], [FIXALL-RULES], [FIXALL-RULES-TABLE].

- [x] Generate C#, F# and Rust types from `src/models/code-action-rules.td`; lint fails on stale output (`src/build/vsix/code-action-rules-model.mjs`, `model-generators.test.mjs`).
- [x] Encode [FIXALL-RULES-TABLE] as data conforming to `FixRuleAssociation`; generate into each tier (`src/models/code-action-rules.json` → `rules_generated.rs`, `FixAllRules.g.cs`, `FixAllRules.g.fs`).
- [x] Opposing-rule pairs (IDE0007↔IDE0008, IDE0160↔IDE0161, IDE0003↔IDE0009) in the table, not code.

## Phase 2: F# Batch Fixes (P0)

Implements [FIXALL-SCOPES] for F#.

- [x] Batch form for remove unused open, simplify name, remove unused declaration, `_` prefix, add `new`.
- [x] Scope resolution: containing binding/type (AST), document, project (`FSharpProjectOptions`), solution (`FSharpFixAll.fs` `scopeFiles` + `enclosingRange`, tested in `FSharpFixAllTests`).
- [x] Merge per-file edits from AST ranges; drop and report overlaps (`FSharpFixAll.mergeFileEdits`, Serilog report).
- [x] Failing E2E first: two-project F# fixture, fix-all unused opens per scope (bug #577) — `FSharpFixAllTests`.

## Phase 3: C# Fix All (P0)

Implements [FIXALL-SCOPES] for C#.

- [x] Detect `GetFixAllProvider()` + `GetSupportedFixAllScopes` per listed fix; record `EquivalenceKey`.
- [x] Compute fix-all via `FixAllContext` for each scope; refactor-all where the provider supports it.
- [x] Failing E2E first: "Use implicit type" across a real multi-project `.sln`.

## Phase 4: LSP Command Flow (P0)

Implements [FIXALL-LSP].

- [x] One `Fix all: <title>…` action per fix-all-capable action, running `sharplsp.fixAll` (`code_actions/fix_all.rs`, `fixall_command_tests.rs`).
- [x] `sharplsp.fixAll`: scope + enforce prompts via `window/showMessageRequest` (`code_actions/command.rs`; server→client correlation on lspkit `Outbound`, `client_requests.rs`).
- [x] Cancellable `$/progress`; single `workspace/applyEdit` with `needsConfirmation` annotations.
- [x] Post-apply re-check of the scope; report fixed/remaining counts; never silent.
- [x] `source.fixAll.sharplsp` for `codeActionsOnSave` (document scope, non-enforcing — `capabilities.rs`, `code_actions.rs`, `fixall_enforce_tests.rs`).

## Phase 5: Enforcement Writers (P0)

Implements [FIXALL-ENFORCE].

- [x] Lossless `.editorconfig` CST module in the host (parse/write, comments preserved) — `code_actions/editorconfig.rs`.
- [x] Target-file and section resolution; create root `.editorconfig` when absent — `editorconfig::resolve_target` / `ensure_root`.
- [x] Detect overriding nested `.editorconfig`/sections and include them in the edit — `editorconfig::find_overriding_files`.
- [x] `Directory.Build.props` XML DOM writer with list-property merge — `code_actions/msbuild_props.rs` (`quick_xml`).
- [x] TOML writer via existing serializer — `code_actions/enforce.rs` (`toml::Table`).
- [x] Sidecar analyzer-config reload + `workspace/diagnostic/refresh` after apply (verified via `pull_diagnostics::changes` watcher reload in `fixall_enforce_tests.rs`).
- [x] E2E: enforce IDE0007 → new explicit type is an editor error **and** a `dotnet build` error (`fixall_enforce_tests.rs` `fix_all_and_enforce_ide0007_fails_dotnet_build_on_new_explicit_type`).
- [x] E2E: enforce SLSPF0102 → new unused `open` is an error.

## Phase 6: VS Code UX (P1)

Implements [FIXALL-VSCODE].

- [x] QuickPick: scopes + multi-select associated rules with severity; Signals state (`fix-all-ui.ts`, `fix-all-rules.generated.ts`, `App.fixAllViolations`/`fixAllBusy`, host pre-selected `scope`/`enforce` in `command.rs`).
- [x] `withProgress` bound to server progress; result message buttons (`Show Changes`, `Open .editorconfig`).
- [x] Code Style Rules view: rule id, severity, live violation count, `Fix all` / `Fix all and enforce` (`fix-all-rules-view.ts`, `sharplsp.codeStyleRules` view, EN/JA/ZH strings, `fix-all-ui.test.ts`).
- [ ] VSIX E2E (desktop): full flow, preview confirm, Undo restores code and config.

## Phase 7: Performance And Docs (P1)

Implements [FIXALL-PERFORMANCE].

- [x] Bench 10k occurrences / 200 files < 10 s; parallel per project (`FSharpFixAll.fs` bounded parallel per-project solution batches + `FSharpFixAllPerformanceTests.fs` 10k occurrences / 200 real F# files across 4 projects in ~5 s).
- [x] Website docs page (prose classes) + update [SHARPLSP-FEATURES-REFACTORING] table (`src/website/src/docs/fix-all.md`, `docs/specs/SHARPLSP-SPEC.md`).
