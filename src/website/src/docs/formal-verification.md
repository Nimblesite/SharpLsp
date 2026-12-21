---
layout: layouts/docs.njk
title: Formal Verification
description: "Formal verification for F# and C# in SharpLsp: check Muro v0.28.23 books and Lean 4 proofs in your editor, see honest verdicts, and generate xUnit tests."
---

# Formal Verification

SharpLsp brings multi-provider formal verification to **F# and C#** projects without proprietary dependencies or lock-in. F# comes first across workflows, scaffolding, and generated test linkage, while every core verdict and diagnostic projects over standard LSP so any editor benefits alongside VS Code.

SharpLsp runs **Muro** and **Lean 4** for you ([#717](https://github.com/Nimblesite/SharpLsp/issues/717)). In every editor you get:

- diagnostics for refuted proofs, holes and protocol mismatches
- a CodeLens on each declaration showing its verdict
- code actions to verify the file and to generate F# or C# tests
- re-verification on save, with old results marked stale as soon as you edit

VS Code adds the Proof Explorer, file badges, the `Proofs` folder in Solution Explorer, **Go to Proof Definition** from generated tests, `.muro` syntax highlighting and the **Add Formal Verification** wizard.

## Supported Verifiers

| Tool | Role | Languages | Artifacts & CLI |
| --- | --- | --- | --- |
| **[Muro](https://github.com/murolang/muro/releases/tag/v0.28.23) (`v0.28.23`)** | Spec, executable `run`, explicit `evidence`, and session/choreography protocols | **F# and C#** (emits xUnit tests for both + Lean 4) | `.muro`, `muro check --json [--fuel N]`, `muro emit --backend fsharp-test` / `--backend csharp-test` / `--backend lean` |
| **Lean 4** | Batch theorem checking + `sorry` / `admit` / custom-axiom soundness audit | Standalone `.lean` models | `.lean`, `lakefile.toml`, `lean --json`, `lake build` |

### Model-Only Proofs

A `.muro` book or `.lean` file proves properties of a formal model, not of your compiled .NET code. SharpLsp therefore labels every proof **model only, not linked to code**. Passing generated xUnit tests **never** counts as a proof.

## Soundness-First Verdict and Freshness

SharpLsp keeps **verdict** strictly separate from **freshness**:

- **Verdict:** `Proved`, `Failed`, or `Unknown(reason)` where `reason` is one of `MissingEvidence`, `Hole`, `AxiomDependency`, `OutOfFuel`, `Timeout`, `Unsupported`, or `ToolError`.
  - Unsolved holes (`?`, `sorry`, `admit`), custom axioms, timeouts, and fuel exhaustion **never** classify as `Proved`.
  - `OutOfFuel` and `Timeout` count under `Unknown` everywhere in totals, aggregation, and CI gates.
- **Freshness:** `Current`, `Running`, or `Stale`.
  - Editing a file immediately retires its cached freshness to `Stale`. A `Stale` or `Running` proof is never shown or counted as currently proved.

## Muro Workflow (F# First)

SharpLsp ships built-in syntax highlighting, `--` comment toggling, and off-side folding for `.muro` files (derived from Muro `v0.28.23`).

1. Write a specification and proof in a `.muro` book beside your `.fsproj` or `.csproj` project.
2. Check it with Muro (`muro check --json --fuel 2000`, running with `MURO_NO_UPDATE_CHECK=1`). Multi-party protocol disagreements map both endpoints into diagnostic related information.
3. Emit xUnit tests for F# (`muro emit Ledger.muro --backend fsharp-test`) or C# (`--backend csharp-test`), or double-check against Lean 4 (`--backend lean`). Each generated test embeds `DisplayName = "<file>:<line> <def>"` so Test Explorer jumps straight back to the originating `.muro` equation.

## Configuration and Workspace Trust

Configure verifiers in `sharplsp.toml` (see [Configuration](/docs/configuration/)) or VS Code `sharplsp.verify.*` settings:

```toml
[verify]
verifiers = []
verify_on_save = true
timeout_secs = 30
default_fuel = 2000
generate_tests_on_verify = false

[verify.paths]
muro = ""
lean = ""
lake = ""
```

- **Zero-footprint default:** When `verifiers` is empty and no proof or manifest files exist in the workspace, SharpLsp spawns zero verifier processes.
- **Workspace Trust:** Every `sharplsp.verify.paths.*` executable setting is restricted in untrusted workspaces and rejected with `-32015` (`UNTRUSTED_WORKSPACE`) if supplied by an untrusted repo.
