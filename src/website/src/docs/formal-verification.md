---
layout: layouts/docs.njk
title: Formal Verification
description: "One generic formal verification UI for F# and C# in SharpLsp: add formal guarantees and proofs with Lean 4, LeanTesting, Muro, Osprey, and more—favouring none."
---

# Formal Verification

SharpLsp provides **one generic UI** for adding formal guarantees and proofs to **F# and C#** projects with no proprietary dependencies or lock-in. It supports multiple proof languages and systems and **favours none**: every system shares the same wizard, Proof Explorer, Solution Explorer `Proofs` folder, diagnostics, CodeLens verdicts, and **Go to Proof Definition** workflow ([#717](https://github.com/Nimblesite/SharpLsp/issues/717)).

{% video "formal-verification" %}

In every LSP editor you get:

- diagnostics for refuted proofs, unsolved holes, custom axioms, drift, and protocol mismatches
- CodeLens verdicts on declarations and links between code and proofs
- code actions to verify a file and, where a system supports it, generate F# or C# tests
- re-verification on save, with cached results marked `Stale` the moment you edit

VS Code adds the Proof Explorer, file badges, the `Proofs` folder in Solution Explorer, **Go to Proof Definition** from Test Explorer, and the **Add a Guarantee…** wizard.

## Supported Proof Systems (A–Z)

The first release treats four proof systems equally, listed alphabetically. **Coq (Rocq)** is next, followed by LeanCIL, Sizzle, Dafny, F\*, CsVerify, and others — adding a system requires one host backend and **no editor changes**.

| System | Role | F# & C# Integration | Files & CLI |
| --- | --- | --- | --- |
| **[Lean 4](https://lean-lang.org/)** | Standalone dependently typed theorem prover with batch checking and soundness audit | Standalone `.lean` models beside F# or C# projects (labeled *model only* unless bridged) | `.lean`, `lakefile.toml`, `lean --json`, `lake build` |
| **[LeanTesting](https://github.com/wieslawsoltes/LeanTesting)** | Code-bridge and differential conformance provider linking .NET methods to Lean 4 theorems | Links F# and C# methods to Lean theorems; C# method proof coverage, `LT0001`–`LT0004` drift diagnostics, and xUnit conformance tests (inventory reads `*.cs` only) | `leantesting.json`, `laws-manifest.json`, `method_inventory.json`, `conformance_vectors.json` |
| **[Muro](https://muro-lang.dev)** | Standalone spec, executable `run`, explicit `evidence`, and session/choreography protocol verifier | F# and C# xUnit test emission (`DisplayName` links back to proof lines) and Lean 4 cross-check (model proofs labeled *model only*) | `.muro`, `muro.toml`, `muro check --json`, `muro emit --backend fsharp-test` / `csharp-test` / `lean` |
| **[Osprey](https://www.ospreylang.dev/docs/proofs/formal-verification/)** | `@bound` / `@requires` / `@ensures` promises (`types=bounded`) and `theorem` proofs (`types=dependent`) | Standalone Osprey proofs alongside F# or C# projects (listed under *Not linked to code*; no test generation yet) | `.osp`, `.ospml`, `osprey.toml`, `osprey <project> --check` |

### Lean 4

- **Role:** Batch theorem checking with `sorry`, `admit`, and custom-axiom soundness auditing.
- **.NET integration:** Proves standalone models and state machines alongside F# and C# projects; pairs with code bridges to bind theorems to .NET implementations.
- **Files & CLI:** `.lean`, `lakefile.toml` / `lakefile.lean`, checked via `lean --json` and `lake build`.

### LeanTesting

- **Role:** Code-bridge and differential conformance provider synchronizing .NET code with a Lean 4 proof suite.
- **.NET integration:** Tracks C# method proof coverage via `[LeanLaw]`, `[LeanVectors]`, and `[VerifiesLaw]`, surfaces `LT0001`–`LT0004` drift diagnostics, and links conformance tests in Test Explorer (its inventory reads `*.cs` only).
- **Files & CLI:** `leantesting.json`, `laws-manifest.json`, `method_inventory.json`, `conformance_vectors.json`.

### Muro

- **Role:** Standalone specification, executable `run`, explicit `evidence`, and multi-party session/choreography protocol checker.
- **.NET integration:** Emits F# and C# xUnit tests with `DisplayName = "<file>:<line> <def>"` so Test Explorer jumps straight back to the originating proof line; ships `.muro` syntax highlighting, `--` comments, and folding.
- **Files & CLI:** `.muro`, `muro.toml`, `muro check --json` (with `MURO_NO_UPDATE_CHECK=1`), `muro emit --backend fsharp-test` / `csharp-test` / `lean`.

### Osprey

- **Role:** Built-in [guarantees](https://www.ospreylang.dev/docs/guarantees/) (`@bound`, `@requires`, `@ensures` with `types=bounded`) and [formal verification proofs](https://www.ospreylang.dev/docs/proofs/formal-verification/) (`theorem` with `types=dependent`) checked by Osprey's proof kernel.
- **.NET integration:** Participates in the same Proof Explorer, Solution Explorer `Proofs` folder, diagnostics, and CodeLens workflow alongside F# and C# projects; listed under *Not linked to code* with no generated tests yet.
- **Files & CLI:** `.osp`, `.ospml`, and nearest `osprey.toml`, verified via `osprey <project> --check`.

## One Workflow Across Every System

1. Run **SharpLsp: Add a Guarantee…** from the Command Palette, right-click in a C# or F# editor, Solution Explorer, or Proof Explorer.
2. When not already invoked on a project or open file (and the solution has more than one project), pick an F# or C# project (F# projects are listed first).
3. Choose **one** proof system from the neutral, strictly alphabetical list (nothing is preselected). Each entry says whether its checker is **Installed**, **Installs automatically**, or is **Not available** for your computer.
4. The host writes that system's starter proof into the project's folder without overwriting existing files, updates `[verify]` in `sharplsp.toml`, opens the proof beside your code, and runs the initial check. A missing checker is downloaded and installed first, with progress you can cancel.

### Model-Only Proofs vs. Code Bridges

Standalone proof files prove properties of a formal model, not of compiled .NET code. SharpLsp labels unlinked proofs **model only, not linked to code**. Passing generated tests **never** counts as a formal proof or increments .NET method proof coverage.

## Soundness-First Verdict and Freshness

SharpLsp keeps **verdict** strictly separate from **freshness**:

- **Verdict:** `Proved`, `Failed`, or `Unknown(reason)` where `reason` is one of `MissingEvidence`, `Hole`, `AxiomDependency`, `OutOfFuel`, `Timeout`, `Unsupported`, or `ToolError`.
  - Unsolved holes (`?`, `sorry`, `admit`), custom axioms, timeouts, and fuel exhaustion **never** classify as `Proved`.
  - `OutOfFuel` and `Timeout` count under `Unknown` everywhere in totals, aggregation, and CI gates.
- **Freshness:** `Current`, `Running`, or `Stale`.
  - Editing a file immediately retires its cached freshness to `Stale`. A `Stale` or `Running` proof is never shown or counted as currently proved.

## Configuration and Workspace Trust

Shared settings in `sharplsp.toml` (see [Configuration](/docs/configuration/)) and VS Code `sharplsp.verify.*` apply equally to every registered proof system. System-specific options belong in that system's own config file or under `[verify.options.<id>]`.

```toml
[verify]
verifiers = []
verify_on_save = true
timeout_secs = 30
install_tools = true

[verify.paths]
# Map any tool name to an explicit executable path; omitted tools resolve from PATH.
```

- **Zero-footprint default:** When `verifiers` is empty and no matching proof or manifest files exist in the workspace, SharpLsp spawns zero verifier processes.
- **Automatic installing:** When a checker is needed and missing, SharpLsp installs a pinned version into its own folder and verifies its SHA-256 before anything runs. It changes no `PATH` or shell profile, and your own tool on `PATH` or in `[verify.paths]` always wins. Set `install_tools = false`, or turn off `sharplsp.verify.installTools`, to install checkers yourself. Untrusted workspaces never install anything. LeanTesting is a .NET tool and needs the .NET SDK.
- **Workspace Trust:** `sharplsp.verify.paths` is restricted in untrusted workspaces and rejected with `-32015` (`UNTRUSTED_WORKSPACE`) if supplied by an untrusted repository.
