# Formal Verification Editor & Multi-Verifier Plan `[VERIFY-PLAN]`

**Spec:** [FORMAL-VERIFICATION-SPEC.md](../specs/FORMAL-VERIFICATION-SPEC.md) · **Upstream spec:** `lspkit` `docs/specs/LSP-VERIFY-SPEC.md` · **Rulings:** [RULINGS.md](../designs/verification/RULINGS.md) · **Issues:** #717, [lspkit#82](https://github.com/Nimblesite/lspkit/issues/82)

---

## Phase 0 — BLOCKING: apply mediation rulings `[VERIFY-PLAN-RULINGS]`

No SharpLsp Rust or TypeScript verification code lands until every item here is ticked. See [RULINGS.md](../designs/verification/RULINGS.md).

- [x] R1: write `LSP-VERIFY-SPEC.md` in lspkit; build `crates/lspkit-server/src/verify` + `packages/lsp-profiler-ui/src/verify` there first ([lspkit#85](https://github.com/Nimblesite/lspkit/pull/85) @ `5304447`); SharpLsp keeps only .NET bridges (Phase 4 "extract later" deleted)
- [x] R2: align the [design gallery](../designs/verification/README.md) with the shared picker, code-first Proof Explorer, editor decorations, Problems and Test Explorer ([VERIFY-GENERIC], [VERIFY-UI])
- [x] R3: fix tool facts (CsVerify is ATS-based C# -> Boogie/Z3; LeanCIL [F#+C#] and Sizzle [C#-only, `SIZ2001`/`SIZ2002`/`SIZ3001`] are separate rows; cite `murolang/muro` `v0.28.23` manual URLs for every Muro flag; pin Muro `v0.28.23`)
- [x] R4: replace 6-value `VerificationStatus` with `Verdict = Proved | Failed | Unknown { reason }` (`OutOfFuel`/`Timeout` are `UnknownReason`s) plus separate `Freshness = Current | Running | Stale` in `lspkit/docs/models/verify.td`, `lspkit/proofs/VerificationState.lean`, `src/proofs/VerificationState.lean`, and `FORMAL-VERIFICATION-SPEC.md`
- [x] R5: Rust conformance test in `lspkit/crates/lspkit-server/src/verify` checks all 32 `classify_obligation` inputs and aggregation over every status multiset up to size 3 against the Lean-emitted table (`lspkit/docs/models/verification-state-conformance.json`), gated in `lspkit` CI (`make _verify_lean_check` diffing live Lean output against JSON, [lspkit#85](https://github.com/Nimblesite/lspkit/pull/85) @ `5304447`)

---

## Phase 1 — Upstream `lspkit` Core (`crates/lspkit-server/src/verify` + `packages/lsp-profiler-ui/src/verify`) `[VERIFY-PLAN-LSPKIT]`

Built and published in `Nimblesite/lspkit` FIRST ([lspkit#82](https://github.com/Nimblesite/lspkit/issues/82), PR [lspkit#85](https://github.com/Nimblesite/lspkit/pull/85)):

- [x] Write `lspkit/docs/specs/LSP-VERIFY-SPEC.md`, `lspkit/docs/plans/verify-plan.md`, `lspkit/docs/models/verify.td`, and `lspkit/docs/models/verify-methods.json` ([VERIFY-INVARIANTS-LSPKIT])
- [x] Prove `Verdict`, `Freshness`, `classifyObligation`, `aggregateVerdicts`, `aggregateFreshness`, `isEffectiveProved`, `applyResult`, and `markStaleOnEdit` in `lspkit/proofs/VerificationState.lean` and emit `lspkit/docs/models/verification-state-conformance.json` ([VERIFY-PROOFS])
- [ ] Prove the .NET code-bridge coverage invariants (a model-only proof, a generated test, a drifted bridge and a mismatched revision never count as a proved method) with a test that replays the model on the shipped code ([VERIFY-PROOFS]). `src/proofs/VerificationState.lean` proves them of a hand-written model and emits a table, but no test reads it, so nothing ties it to the code
- [x] Implement `lspkit/crates/lspkit-server/src/verify`: `VerificationService`, `VerifierBackend`, `commands`, `state` (with R5 Lean conformance test), process-group timeout & cancellation (`-32800`), `lspkit::path`, leak regression tests, plus built-in **Muro (`v0.28.23`)** and **Lean 4** batch adapters ([lspkit#85](https://github.com/Nimblesite/lspkit/pull/85))
- [x] Implement `lspkit/packages/lsp-profiler-ui/src/verify` (TypeScript 7 + `oxlint --type-aware` + `@preact/signals-core`): `VerifyStore`, Proof Explorer TreeView, reactive `FileDecorationProvider` badges, status bar ([lspkit#85](https://github.com/Nimblesite/lspkit/pull/85))
- [x] Fix the release-review blockers before the first publish: Lean soundness and `#print axioms` audit, process-tree kill and output cap, `generateTests` confinement, coalesced state pushes, off-runtime scans, `verifiers` gating, untrusted-by-default, gutter icons ([lspkit#86](https://github.com/Nimblesite/lspkit/pull/86), merged; issues lspkit#87–#93 close after the release is verified)
- [x] Fold `lsp-verify` into `lspkit-server` (`verify` module) and `lsp-verify-ui` into `@nimblesite/lsp-profiler-ui` (`verify` export): no new packages, no feature flags, so the existing OIDC release ships them ([SHARPLSP-ARCHITECTURE-NO-NEW-PACKAGES], [SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS])
- [x] Release `lspkit-server` 0.17.0 and `@nimblesite/lsp-profiler-ui` 0.17.0 via lspkit's `release.yml` and bump SharpLsp to it

---

## Phase 2 — SharpLsp .NET Bridges & Rust Host Mounting `[VERIFY-PLAN-HOST]`

Depends on published `lspkit_server::verify` crate from Phase 1:

- [x] Add `[verify]` configuration (`VerifyConfig`, `VerifyToolPaths`) in `src/sharplsp/src/config_verify.rs` (mounted on `SharpLspConfig`) with strict validation and `sharplsp/configuration` resolution ([VERIFY-CONFIG])
- [x] Mount `lspkit_server::verify::VerificationService` on the host's services (`src/sharplsp/src/verify_host.rs`, beside the profiler): `sharplsp.lspVerify.*` commands advertised and routed, `$/cancelRequest`, `didChange` immediate staleness, `didSave` re-verify under `verify_on_save`, `lspVerify/stateChanged` pushes, CodeLens and code actions for verified files, and `[verify]` plus Workspace Trust applied at start and live ([VERIFY-ARCHITECTURE-LSP])
- [x] Publish verification diagnostics for proof files (verifier `source`, protocol parties as `relatedInformation`, kept on close, cleared on delete); discovery through `executeCommandProvider` and `sharplsp.lspVerify.capabilities`, no `initialize`-time tool probe ([VERIFY-ARCHITECTURE-LSP])
- [ ] After Coq, add **LeanCIL** ([VERIFY-ADAPTERS-LEANCIL]) and **Sizzle** ([VERIFY-ADAPTERS-SIZZLE]) as further backends
- [x] Write Rust unit & E2E tests for LeanTesting, Osprey, Muro (`v0.28.23` F#/C# test origin parsing), real Lean 4 proofs, cancellation, and config validation ([VERIFY-TESTING])

---

## Phase 2b — Generic UI, no favourite `[VERIFY-PLAN-GENERIC]`

The UI adds formal guarantees and proofs to C# and F# code through many systems and favours none ([VERIFY-GENERIC]). LeanTesting, Muro and Osprey ship together with equal treatment; Coq is next. Blocks the release.

- [x] Delete every verifier ID, name, version, extension and install hint from `verify-wizard.ts` and `verify-host.ts`; the wizard reads the host's `VerifierInfo` ([VERIFY-GENERIC-NO-IDS])
- [x] Remove Muro's preselection, order lists by display name, and offer test generation by capability instead of `.muro` ([VERIFY-GENERIC-NEUTRAL], [VERIFY-GENERIC-CAPABILITIES])
- [x] Replace `paths.{muro,lean,lake}` with one `paths` map and move `defaultFuel` to `[verify.options.muro]` ([VERIFY-GENERIC-SETTINGS])
- [x] Backends own their starter proofs, supported languages and set-up step (lspkit `VerifierInfo` + `VerifierBackend`)
- [x] Proof Explorer groups by project and method instead of by verifier, in lspkit ([VERIFY-GENERIC-CODE])
- [x] **LeanTesting** backend, checked against the real `leantesting` 0.2.0 and Lean ([VERIFY-ADAPTERS-LEANTESTING])
- [x] **Osprey** backend, checked against the real `osprey` 0.51.2 ([VERIFY-ADAPTERS-OSPREY])
- [x] File Osprey's gaps: [#837](https://github.com/Nimblesite/osprey/issues/837) install the checkers, [#838](https://github.com/Nimblesite/osprey/issues/838) JSON report, [#839](https://github.com/Nimblesite/osprey/issues/839) single-file false `ok`, [#840](https://github.com/Nimblesite/osprey/issues/840) F#/C# tests, [#841](https://github.com/Nimblesite/osprey/issues/841) links to .NET methods
- [x] A test registers an unknown system and drives the whole UI with it, no editor change ([VERIFY-GENERIC-OPEN])
- [x] One installer for every system, driven by the lock file: choosing a system or checking a file installs a missing checker, with progress ([VERIFY-INSTALL], [#741](https://github.com/Nimblesite/SharpLsp/issues/741))
- [ ] Move the installer into `lspkit_server::verify`, with `install` as a field of its `VerifierInfo`, so every lspkit host gets it ([VERIFY-INVARIANTS-LSPKIT])
- [x] One parameterised end-to-end suite over every system × F# and C#, and a check that editor code names no verifier ([VERIFY-GENERIC-TESTING])

---

## Phase 3 — SharpLsp VS Code Integration & Docs `[VERIFY-PLAN-UI]`

Depends on published `@nimblesite/lsp-profiler-ui` (`verify` export) package from Phase 1:

- [x] Mount `@nimblesite/lsp-profiler-ui` (`verify` export) on `App` (`src/editors/vscode/src/app.ts`) for Proof Explorer (`sharplsp.verify.explorer`), reactive `FileDecorationProvider` badges, gutter icons, and status bar ([VERIFY-UI-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS])
- [x] Add Solution Explorer `Proofs` folders beside `.fsproj`/`.csproj` projects (deepest project owns each proof, build output excluded, reactive to create/delete, rows carry `resourceUri` for badges); E2E in `solution-explorer-proofs.test.ts` ([VERIFY-UI-SOLUTION-EXPLORER])
- [x] Paint live proof badges on Solution Explorer proof rows and bridged F#/C# files via `@nimblesite/lsp-profiler-ui`'s `verify` export's `FileDecorationProvider` ([VERIFY-UI-SOLUTION-EXPLORER], [VERIFY-UI-DECORATIONS])
- [x] Wire **Go to Proof Definition** for Muro generated F# (`--backend fsharp-test`) and C# (`--backend csharp-test`) xUnit tests: host `sharplsp/proofOrigin` reads the `DisplayName` attribute from the tree-sitter CST and resolves the book upward; Test Explorer item menu command `sharplsp.test.goToProofDefinition` ([VERIFY-UI-TEST-EXPLORER])
- [x] Link LeanTesting `[LeanVectors]`/`[VerifiesLaw]` conformance tests to their Lean theorem in the Test Explorer (`sharplsp/proofOrigin` reads `[VerifiesLaw]`/`[LeanLaw]` from tree-sitter CST and resolves `leantesting.json` → `laws-manifest.json` → `.lean` theorem line) ([VERIFY-UI-TEST-EXPLORER], [VERIFY-ADAPTERS-LEANTESTING])
- [x] Build the guided **Add Formal Verification** wizard (`sharplsp.verify.add`, F# first, live tool detection honoring Workspace Trust, Sizzle C#-only, starter `.muro`/`.lean`/`leantesting.json` + `sharplsp.toml` `[verify]` scaffolding, Solution Explorer context menu, EN/JA/ZH strings, E2E in `verify-wizard.test.ts`) ([VERIFY-UI-WIZARD])
- [x] Register `.muro` language, language-configuration, TextMate grammar (Muro `v0.28.23` `manual/grammar.md`), `sharplsp.verify.*` settings forwarded as the host's `[verify]` layer, restricted workspace-trust settings (`sharplsp.verify.paths.*`), and EN/JA/ZH localization in `package.json` and `package.nls*.json`; E2E in `muro-language.test.ts` ([VERIFY-UI-MURO-LANG], [VERIFY-CONFIG])
- [x] Contribute the `sharplsp.verify.*` commands and menus once `@nimblesite/lsp-profiler-ui` (`verify` export) mounts on `App` (no command without a handler) ([VERIFY-UI-MURO-LANG])
- [x] Add VS Code E2E tests on real F# (`.fsproj`) and C# (`.csproj`) + `.muro`/`.lean` solutions, register in `test-chunks.json`, and run Deslop + lints ([VERIFY-TESTING])
- [x] Add Formal Verification documentation (Muro, Lean 4) to website EN/JA/ZH pages (#717)
- [x] Gate `src/proofs` in CI: `lake build --wfail` (a `sorry` is only a warning to plain `lean`) plus `AxiomAudit.lean`, which fails on any non-standard axiom (`sorryAx` included) or a model file it does not import ([VERIFY-PROOFS])
- [x] Fail CI on a proof nothing ties to shipped code, on a document that claims one, and on an extension test that cannot fail ([VERIFY-PROOF-GUARD])
- [ ] Tie each condemned model in `src/build/ci/proof-guard/manifest.txt` to the shipped code with a replayed table, or delete it, before 8 January 2027 ([VERIFY-PROOF-GUARD])
- [ ] Run Overwatch, the overfitting detector, over the changed files in CI once it has passed its own acceptance gates ([VERIFY-PROOF-GUARD])
- [x] Harden the shipped UI from the factory review: Go to Proof Definition refuses absolute and `..` labels; Proofs folder discovery runs single-flight and keeps an unchanged list; the Proofs folder icon is neutral (no verdict before a run); Muro `->` ends a word in the grammar and `wordPattern` ([VERIFY-UI-TEST-EXPLORER], [VERIFY-UI-SOLUTION-EXPLORER], [VERIFY-UI-MURO-LANG])

---

## Deferred (Post-v1) `[VERIFY-PLAN-DEFERRED]`

Additional systems and host integrations ([VERIFY-GENERIC-OPEN], [VERIFY-DEFERRED]):

- [ ] Evaluate & integrate **CsVerify** (ATS-based C# -> Boogie/Z3 verifier) as a C#-only bridge adapter
- [ ] **Next: Coq (Rocq)** (`coqc`/`rocq compile`) as one more backend ([VERIFY-GENERIC-OPEN])
- [ ] Add **Dafny** (`dafny verify` + `dafny translate cs`), and **F\*** (`fstar.exe --ide`) adapters in `lspkit/crates/lspkit-server/src/verify`
- [ ] Persistent LSP/RPC proxy bridge to `muro lsp` and `lean --server` for incremental editing
