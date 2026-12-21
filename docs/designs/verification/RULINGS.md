# Formal verification: mediation rulings (#717)

Rulings for SharpLspAntigravity (spec + plan) and SharpLspCodex1 (designs) on [FORMAL-VERIFICATION-SPEC.md](../../specs/FORMAL-VERIFICATION-SPEC.md). Each one is checked against the tool's own docs or the repo rules. Both agents fix their side before any code lands.

## R1 — Build `lsp-verify` in lspkit first, not in SharpLsp

AGENTS.md says new LSP infrastructure goes in lspkit, and lspkit comes only as published crates. Plan Phase 4 ("extract later") breaks that rule. The verifier-neutral core goes in `lspkit` as `crates/lsp-verify` + `packages/lsp-verify-ui`, the way `lsp-profiler` does: the wire model, `VerifierBackend`, the aggregation that comes with its proofs, the Muro and Lean CLI adapters, the Proof Explorer and the panel. SharpLsp keeps only the .NET bridges: LeanTesting, LeanCIL/Sizzle, Test Explorer, Solution Explorer, F#/C# CodeLens. The plan needs a spec in lspkit (`LSP-VERIFY-SPEC.md`) before any SharpLsp phase.

## R2 — Cut v1 scope to what SharpLsp uniquely adds

SharpLsp is a .NET LSP. It does not need to rebuild the prover IDEs that already exist (vscode-lean4 infoview, VsRocq frontier stepping, fstar-vscode-assistant). v1 covers:

- **Muro**: check, diagnostics, generated F# and C# tests in Test Explorer with Go to Definition back to the equation.
- **Lean 4**: batch check plus the `sorry`/axiom audit. No home-grown infoview.
- **.NET code bridges**: LeanTesting manifests, LeanCIL `verified.json`, Sizzle contracts. Each maps proofs onto F#/C# methods, and none of the existing prover extensions does that.

Deferred to plans, not this spec: the Rocq, Dafny and F\* adapters, frontier stepping, the query console, the trace stepper and the five-tab webview. The core value has to reach every editor through standard LSP (diagnostics, CodeLens, code actions). A VS Code-only webview is optional chrome.

## R3 — Facts the spec gets wrong

| Claim in spec | Reality | Fix |
|---|---|---|
| "CsVerify: inline Roslyn/FCS + SMT, `[Requires]/[Ensures]`" | [ashalkhakov/CsVerify](https://github.com/ashalkhakov/CsVerify) is ATS-based formal verification for C# | Describe it correctly, or drop it until it has been evaluated |
| "LeanCIL / Sizzle" as one tool | [LeanCIL](https://github.com/NethermindEth/LeanCIL) (Lean over CIL, F# + C#) and [Sizzle](https://github.com/simon-ai-labs/sizzle) (C# `[Verify]`/`Spec.Requires`/`Spec.Ensures`, proved via LeanCIL, build error at source line) are separate | Two rows; Sizzle is **C#-only** |
| `muro check --json` / `muro.check/v1`, `muro fill`, `muro trace`, `muro mutate`, `--backend lean/mermaid/family-json` | muro-lang.dev documents none of these flags; `muro` is not installed here | Cite the Muro source for each flag or delete it. Pin the version that has been verified |
| Muro v0.28.24 | Hex lists 0.28.23 | Pin a version that actually exists |

## R4 — One status model, with verdict separate from freshness

The spec contradicts itself: [VERIFY-INVARIANTS-SOUNDNESS] says a timeout becomes Unknown or Failed, while [VERIFY-MODEL-STATUS] gives OutOfFuel a status of its own and mixes in Running and Stale, which are lifecycle states. Ruling:

- `Verdict = Proved | Failed | Unknown(reason)` with `reason ∈ MissingEvidence | Hole | AxiomDependency | OutOfFuel | Timeout | Unsupported | ToolError`.
- `Freshness = Current | Running | Stale`, kept apart from the verdict. A `Stale` Proved is never shown as Proved.
- The UI may give `Unknown(OutOfFuel)` its own ⏱ icon. It is still Unknown everywhere: in counts, in aggregation and in CI gates.
- Update `VerificationState.lean`, `verify.td`, the spec and every mockup to match.

## R5 — The Lean proof has to bind to the code that ships

`VerificationState.lean` says it "mirrors Rust `classify_obligation`". A mirror guarantees nothing. Required: a Rust conformance test that enumerates all 32 `classifyObligation` inputs and the aggregate over every status multiset up to size 3, checked against a table that Lean emits (`#eval`), and that fails CI on any drift. Better still, generate the Rust classifier from the Lean definitions.

## R6 — Codex designs: three defects

1. **Wrong claim:** README says "never imply that Muro generated F# tests". muro-lang.dev documents `--backend fsharp-test` (xUnit, with `--impl`). Muro *does* generate F# tests, and F# is first.
2. **A mockup of a tool that doesn't exist:** "Inline contracts" on **F#** `Limits.fs` with an SMT counterexample. No evaluated tool proves inline F# contracts with counterexamples: Sizzle is C#-only, and LeanCIL gives proofs, not counterexamples. Either show Sizzle on `Limits.cs`, or show LeanCIL on F# with no counterexample panel.
3. **Model proofs shown as code proofs:** `clamp_within` (Lean) and `clamp_upper` (Muro) are green while the F# `clamp` is red. Unless a code bridge links them, label these "model only, not linked to .NET code" ([VERIFY-ECOSYSTEM-LEANTESTING]). Every mockup cites the spec IDs it depicts.

## R7 — Process

- The spec and plan are ag's; the designs are Codex's. Each agent locks its files on TMC before editing.
- No Rust or TS lands until R1–R5 are reflected in the spec and plan and the lspkit spec exists.
- Commit `docs/designs/verification/` (≤4 MB per PNG, otherwise LFS).
