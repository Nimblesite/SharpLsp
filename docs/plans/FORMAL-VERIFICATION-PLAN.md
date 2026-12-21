# Formal Verification Editor & Multi-Verifier Plan `[VERIFY-PLAN]`

**Spec:** [FORMAL-VERIFICATION-SPEC.md](../specs/FORMAL-VERIFICATION-SPEC.md) · **Issues:** #717, [lspkit#82](https://github.com/Nimblesite/lspkit/issues/82)

---

## Phase 0 — BLOCKING: apply mediation rulings `[VERIFY-PLAN-RULINGS]`

No Rust or TypeScript beyond the wire model lands until every item here is ticked. See [RULINGS.md](../designs/verification/RULINGS.md).

- [ ] R1: write `LSP-VERIFY-SPEC.md` in lspkit; build `crates/lsp-verify` + `packages/lsp-verify-ui` there first; SharpLsp keeps only .NET bridges (delete Phase 4 "extract later")
- [ ] R2: cut v1 to Muro + Lean batch check + LeanTesting/LeanCIL/Sizzle bridges; move Rocq/Dafny/F\*/frontier/query/trace/webview tabs to a deferred section
- [ ] R3: fix tool facts (CsVerify is ATS-based; LeanCIL and Sizzle are separate, Sizzle is C#-only; cite or delete unverified `muro` flags; pin a real Muro version)
- [ ] R4: replace the 6-value `VerificationStatus` in `verify.td`, the spec and `VerificationState.lean` with `Verdict = Proved | Failed | Unknown(reason)` (OutOfFuel/Timeout are reasons) plus a separate `Freshness = Current | Running | Stale`; Codex's designs already follow this
- [ ] R5: Rust conformance test checks `classify_obligation` and aggregation against a table emitted by Lean, failing CI on drift

## Phase 1 — Formal State Proof & TypeDiagram Wire Model `[VERIFY-PLAN-MODEL]`

- [x] Prove soundness aggregation, failure dominance, generation monotonicity, and edit-frontier retraction in `src/proofs/VerificationState.lean` and register it in `src/proofs/lakefile.toml` ([VERIFY-PROOFS])
- [x] Declare the verifier-neutral wire model in `src/models/verify.td` (`VerifierCapabilities`, `VerificationStatus`, `VerificationObligation`, `ProofStateSnapshot`, `FrontierStepParams`, `CounterexampleTrace`, `ProtocolDiagram`, `CodeBridgeLink`, `GeneratedArtifact`, `VerifierQueryResult`, `ScaffoldVerifyParams`, etc.) ([VERIFY-MODEL])
- [x] Add `src/build/vsix/verify-model.mjs` generating `src/sharplsp/src/verify/model_generated.rs` and `src/editors/vscode/src/verify/model.generated.ts`, and wire `--check` into `src/build/vsix/model-generators.test.mjs` and `Makefile` ([VERIFY-MODEL])

## Phase 2 — Rust Multi-Verifier Host & Pluggable Adapters `[VERIFY-PLAN-HOST]`

- [ ] Add `[verify]` configuration (`VerifyConfig`, `VerifyToolPaths`) to `src/sharplsp/src/config.rs` with strict validation and `sharplsp/configuration` resolution ([VERIFY-CONFIG])
- [ ] Implement `src/sharplsp/src/verify/` core engine: `VerifyHost`, `VerificationService`, `VerifierBackend` trait, soundness aggregator, generation/frontier state in `HostState`, process-group timeout & cancellation (`-32800`), command registry (`sharplsp.lspVerify.*`), and capability block under `experimental.lspVerify` ([VERIFY-ARCHITECTURE], [VERIFY-INVARIANTS])
- [ ] Implement **Muro** adapter (`muro check --json` `muro.check/v1`, protocol party `relatedInformation`, hole extraction & `muro fill`, `muro trace --json` / `--generate`, `muro emit --backend fsharp-test / csharp-test / lean / mermaid`, `muro run` / `muro mutate`) ([VERIFY-ADAPTERS-MURO])
- [ ] Implement **Lean 4** adapter (`lean --json`, `lake`, `sorry`/`axiom` soundness audit, cursor goal/tactic snapshot, `#check`/`#eval`/`#print axioms` query runner) ([VERIFY-ADAPTERS-LEAN])
- [ ] Implement **LeanTesting** code-bridge adapter (`leantesting.json`, `laws-manifest.json`, `method_inventory.json`, `conformance_vectors.json`, F#/C# coverage math, drift detection, bidirectional method ↔ theorem links) ([VERIFY-ADAPTERS-LEANTESTING])
- [ ] Implement **LeanCIL** (`verified.json`, `leancil blockers/verify/new-proof`), **Rocq/Coq** (`coq-lsp`/`vsrocqtop` frontier stepping + queries), **Dafny** (`dafny verify` + counterexample trace parser + C# translate), **F\*** (`fstar.exe --ide` chunk frontier), and **CsVerify** inline contract adapters behind the same `VerifierBackend` trait ([VERIFY-ADAPTERS])
- [ ] Wire `VerifyHost` into `src/sharplsp/src/main.rs`, `capabilities.rs`, `service_notifications.rs` (cancellation, config reload, edit frontier retraction), `code_lens.rs`, `code_actions.rs`, and `diagnostic_publish.rs` ([VERIFY-ARCHITECTURE-LSP])
- [ ] Write Rust unit & E2E tests covering real Lean 4 proofs, Muro `muro.check/v1` + F#/C# test source links + trace stepping, LeanTesting manifests, Rocq/Dafny/F*/LeanCIL/CsVerify adapters, cancellation, and config validation ([VERIFY-TESTING])

## Phase 3 — Interactive Proof Workbench & VS Code Editor UI `[VERIFY-PLAN-UI]`

- [ ] Add centralized reactive `Signal` fields on `App` (`src/editors/vscode/src/app.ts`) for verification capabilities, workspace/file reports, active cursor proof state, pinned proof state, pause/diff toggles, frontier lines, query history, counterexamples/traces, and active filters ([VERIFY-INVARIANTS-STATE])
- [ ] Build the **Interactive Proof Workbench** webview (`src/editors/vscode/src/verify/workbench.ts`, `workbench-html.ts`, `workbench-css.ts`, `workbench-script.ts`) with strict nonce CSP, safe DOM rendering, accessible `tablist`/`tabpanel` + keyboard nav, theme tokens, and all 5 capability-gated tabs (Live Proof State/Infoview with Pin/Pause/Diff/Frontier/Fill-Hole, Obligations & Coverage Matrix, Counterexample & Protocol Trace Stepper, Interactive Query Console, Artifacts & Generated Tests) ([VERIFY-UI-WORKBENCH])
- [ ] Build the **Proof Explorer** TreeView (`sharplsp.verify.explorer`), **Solution Explorer** proof-file inclusion & reactive `FileDecorationProvider` badges, **Gutter & Checked Frontier Decorations**, **Proof CodeLens** (with Fill Hole, Run Generated Tests, Go to Proof), and **Status Bar** indicator ([VERIFY-UI-EXPLORER], [VERIFY-UI-SOLUTION-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS])
- [ ] Build the guided **Add Formal Verification** wizard (`sharplsp.verify.add`, F# first, live tool detection, starter proof + `sharplsp.toml` scaffolding + split view) and **Test Explorer** generated-test → proof-equation Go to Definition linkage ([VERIFY-UI-WIZARD], [VERIFY-UI-TEST-EXPLORER])
- [ ] Register `.muro` language, language-configuration, TextMate grammar, commands, menus, restricted workspace-trust settings, and full EN/JA/ZH localization in `package.json` and `package.nls*.json` ([VERIFY-UI-MURO-LANG], [VERIFY-CONFIG])
- [ ] Add VS Code E2E suites (`verify-workbench.test.ts`, `verify-e2e.test.ts`), register them in `src/editors/vscode/test-chunks.json`, and run full verification + Deslop + lints ([VERIFY-TESTING])

## Phase 4 — Upstream Extraction to `lspkit` & Website Docs `[VERIFY-PLAN-UPSTREAM]`

- [ ] Extract verifier-neutral core (`src/sharplsp/src/verify/service.rs`, `model`, `backend.rs`, Muro/Lean/Rocq/Dafny/F* CLI adapters) into `Nimblesite/lspkit` `crates/lsp-verify` and publish to crates.io ([lspkit#82](https://github.com/Nimblesite/lspkit/issues/82))
- [ ] Extract verifier-neutral VS Code workbench & Proof Explorer (`src/editors/vscode/src/verify/`) into `Nimblesite/lspkit` `packages/lsp-verify-ui` and publish to npm ([lspkit#82](https://github.com/Nimblesite/lspkit/issues/82))
- [ ] Switch SharpLsp onto published `lsp-verify` and `@nimblesite/lsp-verify-ui`, keeping .NET-specific bridges (`LeanTesting`, `LeanCIL`, `CsVerify`, F#/C# Test Explorer & Solution Explorer glue) in SharpLsp ([VERIFY-INVARIANTS-LSPKIT])
- [ ] Add multi-verifier Formal Verification documentation (with Muro, Lean 4, LeanTesting, LeanCIL, Rocq, Dafny, F*, CsVerify guides) to website EN/JA/ZH pages (#717)
- [ ] Live persistent LSP proxy bridge to `muro lsp`, `lean --server` RPC (`$/lean/rpc/*` interactive subexpressions), `coq-lsp`, `dafny server`, and `fstar.exe --ide` for sub-100ms incremental interactive editing
