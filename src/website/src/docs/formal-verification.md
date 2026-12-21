---
layout: layouts/docs.njk
title: Formal Verification
description: "Formal verification for F# and C# in SharpLsp: Muro v0.28.23, Lean 4 batch soundness audits, LeanTesting, LeanCIL over compiled .dll assemblies, and C# Sizzle contracts."
---

# Formal Verification

SharpLsp brings multi-provider formal verification to **F# and C#** projects without proprietary dependencies or lock-in. F# comes first across workflows, scaffolding, and generated test linkage, while every core verdict and diagnostic projects over standard LSP so any editor benefits alongside VS Code.

> **Status ([#717](https://github.com/Nimblesite/SharpLsp/issues/717)).** **Available now:**
> - `.muro` syntax highlighting, comment toggling and folding
> - the Solution Explorer `Proofs` folder
> - **Go to Proof Definition** from Muro-generated tests and LeanTesting `[VerifiesLaw]` tests
> - the **Add Formal Verification** wizard
> - `[verify]` settings, which are accepted now and applied once the engine ships
>
> **Ships with the `lsp-verify` engine:** running verifiers, verdict badges and diagnostics, and the .NET code bridges below.

## Supported Verifiers and .NET Code Bridges

SharpLsp separates standalone proof languages from **.NET code bridges** that bind compiled F# and C# methods to formal theorems.

| Tool | Role | Languages | Artifacts & CLI |
| --- | --- | --- | --- |
| **[Muro](https://github.com/murolang/muro/releases/tag/v0.28.23) (`v0.28.23`)** | Spec, executable `run`, explicit `evidence`, and session/choreography protocols | **F# and C#** (emits xUnit tests for both + Lean 4) | `.muro`, `muro check --json [--fuel N]`, `muro emit --backend fsharp-test` / `--backend csharp-test` / `--backend lean` |
| **Lean 4** | Batch theorem checking + `sorry` / `admit` / custom-axiom soundness audit | Standalone `.lean` models; bridges to F#/C# via LeanTesting or LeanCIL | `.lean`, `lakefile.toml`, `lean --json`, `lake build` |
| **[LeanTesting](https://github.com/wieslawsoltes/LeanTesting)** | Code bridge & differential conformance provider over Lean 4 | **F# and C#** | `leantesting.json`, `laws-manifest.json`, `method_inventory.json`, `method_coverage_baseline.json`, `conformance_vectors.json` |
| **[LeanCIL](https://github.com/NethermindEth/LeanCIL)** | Lean 4 proofs directly over compiled `.dll` CIL bytecode | **F# and C#** | Compiled Release `.dll` + `.lean` theorems + `verified.json` |
| **[Sizzle](https://github.com/simon-ai-labs/sizzle)** | Inline C# `[Rule]` / `[Requires]` / `[Ensures]` / `[Example]` contracts proved via LeanCIL | **C# only** (`net11.0` Release) | `Sizzle.Sdk` / `Sizzle.Contracts`, `dotnet build -c Release -p:SizzleVerifyOnBuild=true`, `SZ2001`–`SZ40xx` |

### Model-Only Proofs vs. Compiled .NET Code Proofs

A standalone `.muro` book or `.lean` file proves properties about a formal model. Unless a code bridge (**LeanTesting**, **LeanCIL**, or **Sizzle**) links that theorem to a compiled `.NET` method, SharpLsp labels it **model only, not linked to .NET code**.

- Passing generated xUnit tests (`muro emit --backend fsharp-test`, `--backend csharp-test`, or LeanTesting conformance vectors) **never** increases formal method proof coverage.
- Coverage denominators come from all compiled methods in the project (`method_inventory.json` or the compiled assembly), including unproved methods.
- A bridged method counts as proved **only** when its verdict is `Proved`, its freshness is `Current`, its bridge has not drifted, and its verified assembly revision matches the current source.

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

## .NET Code Bridges

*Planned: these bridges ship with the `lsp-verify` engine.*

### LeanTesting (F# and C#)

Place `leantesting.json` or `laws-manifest.json` beside your project. SharpLsp reads `laws-manifest.json`, `method_inventory.json`, `method_coverage_baseline.json`, and `conformance_vectors.json` directly in Rust to surface:

- Per-method F# and C# proof coverage against the full method denominator;
- Drift diagnostics (`LT0001`–`LT0004`, including `LT0002` when a method body drifts from its Lean theorem);
- Conformance vector links to your xUnit `[LeanVectors]` / `[VerifiesLaw]` suites.

### LeanCIL (F# and C#)

LeanCIL proves properties over compiled `.dll` CIL bytecode, so F# and C# assemblies work identically. SharpLsp reads `verified.json`, verifies that the assembly revision matches the current source, flags `sorry` or custom axioms, and maps proved CIL methods back to F# and C# source lines. LeanCIL produces proofs rather than SMT counterexamples.

### Sizzle (C# Only)

For C# `net11.0` Release projects referencing `Sizzle.Sdk` or `Sizzle.Contracts`, SharpLsp maps Sizzle diagnostics onto C# method spans:

- `SZ2001` / `SZ2002` → `Failed`, displaying a concrete counterexample witness only when Sizzle supplies one from the compiled DLL.
- `SZ3001` → `Unknown (MissingEvidence)`, even when `-p:SizzleUnproved=true` downgrades the build error to a warning.
- `SZ40xx` → `Unknown (Unsupported)`.

Sizzle is C#-only and never activates on `.fsproj` or `.fs` files.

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
leantesting = ""
leancil = ""
sizzle = ""
```

- **Zero-footprint default:** When `verifiers` is empty and no proof or manifest files exist in the workspace, SharpLsp spawns zero verifier processes.
- **Workspace Trust:** Every `sharplsp.verify.paths.*` executable setting is restricted in untrusted workspaces and rejected with `-32015` (`UNTRUSTED_WORKSPACE`) if supplied by an untrusted repo.
