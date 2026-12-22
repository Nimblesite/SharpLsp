# Formal Verification in SharpLsp `[VERIFY]`

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, is caked in assertions and input permutations and formally verified. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

**Status:** active · **Issues:** #717, [lspkit#82](https://github.com/Nimblesite/lspkit/issues/82) · **Plan:** [FORMAL-VERIFICATION-PLAN.md](../plans/FORMAL-VERIFICATION-PLAN.md) · **Upstream core spec:** `lspkit` `LSP-VERIFY-SPEC.md` (`[LSP-VERIFY]`) · **Design gallery & rulings:** [docs/designs/verification/README.md](../designs/verification/README.md), [RULINGS.md](../designs/verification/RULINGS.md) · **.NET bridge proof:** [VerificationState.lean](../../src/proofs/VerificationState.lean)

---

## One Generic UI, Many Proof Systems `[VERIFY-GENERIC]`

> 🎯 **SharpLsp builds a GENERIC UI that lets people easily add formal guarantees and proofs to their C# and F# code. It supports MANY proof languages and systems and FAVOURS NONE OF THEM.**
>
> **LeanTesting, Muro and Osprey get EQUAL TREATMENT, all in the first release. They are only the beginning:** the list is open, Coq (Rocq) is next, and more follow.

This section governs every other section of this document. A change that breaks one of these rules is wrong, whatever else it achieves.

### The subject is the user's code `[VERIFY-GENERIC-CODE]`

The UI starts from a C# or F# project, file or method and answers "what is guaranteed about this, and how do I guarantee more?" A proof system is a means to that end, shown as a label on a result, never as the thing the user came for.

### No favourite `[VERIFY-GENERIC-NEUTRAL]`

No system is preselected, recommended, highlighted, given its own button, icon, menu or welcome text, or named in a generic label or message. Lists of systems are sorted by display name; only the user's own state (installed, already used in this workspace) may move an entry up. Documentation lists them in the same order and gives each the same structure.

### The editor knows no system `[VERIFY-GENERIC-NO-IDS]`

Editor code contains no verifier ID, name, version, binary name, file extension or install command. Names, summaries, install steps, supported languages, file types, starter proofs and capabilities all come from the host's `VerifierInfo`. Adding a system means adding one backend to the host and changing **nothing** in any editor.

### An open list `[VERIFY-GENERIC-OPEN]`

| System | State |
|---|---|
| [LeanTesting](https://github.com/wieslawsoltes/LeanTesting) | First release, equal treatment |
| [Muro](https://muro-lang.dev) | First release, equal treatment |
| [Osprey](https://www.ospreylang.dev/docs/proofs/formal-verification/) | First release, equal treatment |
| Lean 4 on its own | First release, equal treatment |
| Coq (Rocq) | Next |
| LeanCIL, Sizzle, Dafny, F\*, CsVerify and others | Follow, each as one more backend |

No code, setting, layout or test may assume how many systems there are or which. A test registers a system the editor has never heard of and drives the whole UI with it: if that needs an editor change, the UI is not generic.

"Equal" means the same place in every list, the same wizard steps, the same Proof Explorer rows, the same depth of documentation in every language, and the same end-to-end suite. When a system's own tool cannot do something yet, SharpLsp files an issue with that project and states the limit plainly; it never fills the gap by giving another system a better place.

### Capabilities, not special cases `[VERIFY-GENERIC-CAPABILITIES]`

Systems differ: some check compiled code, some report counterexamples, some generate tests. An action appears when a system advertises the capability and is absent otherwise. A limit (Sizzle checks C# only) is stated plainly where the user meets it.

### Shared settings are shared `[VERIFY-GENERIC-SETTINGS]`

A `sharplsp.verify.*` setting applies to every system. An option only one system understands belongs in that system's own configuration file, or under `[verify.options.<id>]`, never among the shared settings.

### One workflow, tested for all `[VERIFY-GENERIC-TESTING]`

Add, verify, fail, fix, proved and jump between code and proof work the same way in every system. One parameterised end-to-end suite runs that workflow against the real tool of **every** system, in F# and in C# wherever the system supports it. A system that cannot pass the suite is not in the PR ([SHARPLSP-ARCHITECTURE-NO-HALF-BAKED]).

---

## Overview `[VERIFY-OVERVIEW]`

SharpLsp brings multi-provider formal verification to **F# and C#** projects in every editor by mounting `lspkit`'s verifier-neutral `lspkit_server::verify` engine and `@nimblesite/lsp-profiler-ui` (`verify` export) package (the exact same boundary as `lsp-profiler`, [PROFILER-SHARED-LIBRARY]) and adding SharpLsp's **.NET-specific code bridges and IDE integrations**.

**F# and C# are both first-class.** Every flow, starter proof, generated-test integration and E2E suite covers F# as well as C#. That is about the user's language; no proof *system* comes first ([VERIFY-GENERIC-NEUTRAL]).

**v1 focuses on what SharpLsp uniquely adds for .NET developers** (instead of rebuilding standalone prover IDEs like `vscode-lean4` or `VsRocq`):

1. **Lean 4 (batch check + soundness audit):** Batch checking via `lean --json` / `lake build` plus `sorry`/`admit`/custom-axiom auditing. No home-grown infoview in v1.
2. **.NET Code Bridges (SharpLsp-owned):** **LeanTesting** (`leantesting.json`, `laws-manifest.json`, `method_inventory.json`, `conformance_vectors.json`), **LeanCIL** (`verified.json` over compiled F# + C# `.dll` assemblies), and **Sizzle** (C#-only `[Verify]` methods with `Spec.Requires`/`Spec.Ensures`, and `[Transition]` workflows, proved against the compiled assembly with `SIZ2001`/`SIZ2002` counterexamples).
3. **Muro (`v0.28.23`):** `muro check --json` diagnostics with multi-party protocol `relatedInformation`, plus generated **F#** (`--backend fsharp-test`) and **C#** (`--backend csharp-test`) xUnit tests in Test Explorer with Go to Proof Definition back to `<file>:<line> <def>`, and `--backend lean` kernel cross-check.
4. **Standard LSP first:** Every editor receives diagnostics, CodeLens, and code actions over standard LSP; VS Code additionally mounts `@nimblesite/lsp-profiler-ui` (`verify` export) (Proof Explorer, reactive badges, gutter icons, status bar) plus SharpLsp's Solution Explorer proof folders, Test Explorer linkage, and guided setup wizard.

---

## Ecosystem Investigation & Taxonomy `[VERIFY-ECOSYSTEM]`

Formal verification tools for .NET fall into distinct roles. Every v1 tool claim below is pinned and cited to its primary documentation.

### v1 Supported Verifiers & .NET Bridges

| Verifier / Tool | Role | Ownership | Source & Manifests | Verified CLI / Artifacts | F# & C# Support |
|---|---|---|---|---|---|
| **Lean 4** (`lean`, `lake`) | Standalone dependently typed theorem prover (batch check + soundness audit) | `lspkit` (`lspkit_server::verify`) | `.lean`, `lakefile.toml` / `lakefile.lean` | `lean --json`, `lake build`, `sorry`/`admit`/custom `axiom` soundness audit | Proves standalone models & state machines (e.g. SharpLsp's `src/proofs/*.lean`); pairs with **LeanTesting** and **LeanCIL** to bind proofs to .NET code. Model-only proofs are explicitly labeled as not linked to .NET code. |
| **LeanCIL** ([NethermindEth/LeanCIL](https://github.com/NethermindEth/LeanCIL)) | Compiled-CIL binary verifier (Lean 4 over `.dll` IL bytecode) | SharpLsp (.NET bridge) | Compiled `.dll` + `.lean` proofs + `verified.json` | Reads `verified.json` and runs `leancil` verification over compiled Release assemblies (proofs, no SMT counterexamples) | **F# and C#** (operates on compiled .NET CIL bytecode, so F# and C# methods are verified identically). |
| **LeanTesting** ([wieslawsoltes/LeanTesting](https://github.com/wieslawsoltes/LeanTesting)) | **Code-Bridge & Differential Conformance Provider** (not a separate proof language) | SharpLsp (.NET bridge) | `leantesting.json`, `laws-manifest.json`, `method_inventory.json`, `conformance_vectors.json`, `[LeanLaw]` / `[LeanVectors]` / `[VerifiesLaw]` | Reads manifests directly in Rust; surfaces method proof coverage, `LT0001`–`LT0004` drift diagnostics, and xUnit conformance/oracle tests | **C#**: links methods to Lean 4 theorems and tracks proof coverage over every method. Its inventory reads `*.cs` only, so it reports nothing for F# source. Linked conformance tests open in Test Explorer. |
| **Muro** (`v0.28.23`, [release](https://github.com/murolang/muro/releases/tag/v0.28.23), [Hex](https://hex.pm/packages/muro)) | Standalone spec/run/evidence + protocol language | `lspkit` (`lspkit_server::verify`) | `.muro`, `muro.toml` | `muro check --json [--fuel N]` (`muro.check/v1`, [check-json.md](https://github.com/murolang/muro/blob/v0.28.23/manual/check-json.md)), `muro emit --backend fsharp-test` ([fsharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/fsharp-test.md)), `--backend csharp-test` ([csharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/csharp-test.md)), `--backend lean` ([lean.md](https://github.com/murolang/muro/blob/v0.28.23/manual/lean.md)) | **F# and C#** (emits xUnit tests for both, with `DisplayName = "<file>:<line> <def>"`, plus Lean 4 kernel files). Model proofs are labeled *model only, not linked to .NET code* unless linked by a bridge. |
| **Osprey** (`0.51.1`, [docs](https://www.ospreylang.dev/docs/proofs/formal-verification/)) | Language with compile-time promises (`@bound`, `@requires`, `@ensures`) and kernel-checked theorems | SharpLsp | `.osp`, `.ospml`, `osprey.toml` | `osprey <project> --check` ([VERIFY-ADAPTERS-OSPREY]) | Models of F# and C# code; not yet linked to .NET methods ([osprey#841](https://github.com/Nimblesite/osprey/issues/841)). |
| **Sizzle** ([simon-ai-labs/sizzle](https://github.com/simon-ai-labs/sizzle), pilot `0.1.0-pilot.1`) | Inline C# contract attributes proved against compiled `net11.0` Release `.dll` via LeanCIL | SharpLsp (.NET bridge) | `.cs` (`[Verify]`, `Spec.Requires`, `Spec.Ensures`, `[Transition]` via `Sizzle.Contracts` / `Sizzle.Sdk`), `proofs/*.lean` | `dotnet build -c Release -p:SizzleVerifyOnBuild=true`, `sizzle verify / check / catalog / emit-lean / doctor / inspect`; build diagnostics `SIZ2001`/`SIZ2002` (refuted with concrete DLL counterexample), `SIZ3001` (unproved/drifted), `SIZ40xx` | **C#-only** (`net11.0` Release). Displays concrete counterexample witnesses only when Sizzle supplies `SIZ2001`/`SIZ2002`. |

### How LeanTesting Differs `[VERIFY-ECOSYSTEM-LEANTESTING]`

`wieslawsoltes/LeanTesting` is **not** a competing proof language and **not** a duplicate of Muro. It is a **Code-Bridge & Differential Conformance Provider** over Lean 4:

1. **Muro** writes self-contained `.muro` specifications, executable `run` definitions, explicit proofs, and session/choreography protocols, and emits F#/C# xUnit tests (`--backend fsharp-test` / `--backend csharp-test`) or Lean 4 files. Model proofs in `.muro` or standalone `.lean` files carry **no link** to compiled .NET code and MUST be labeled *"model only, not linked to .NET code"*; passing generated tests NEVER increase formal proof counts.
2. **LeanTesting** keeps hand-written .NET implementations and a **Lean 4** proof suite synchronized via `laws-manifest.json`, `[LeanLaw]` anchor diagnostics (`LT0001`–`LT0004`), method-level coverage baselines (`method_inventory.json`), and xUnit vector/oracle differential tests (`[LeanVectors]`, `[VerifiesLaw]`).

In SharpLsp, LeanTesting, LeanCIL, and Sizzle all plug behind `lspkit_server::verify`'s `VerifierBackend` trait by advertising `code_bridge = true`, lighting up the exact same coverage summary, drift diagnostics, and CodeLens jumps between compiled F#/C# methods and their formal proofs.

---

## Hard Invariants `[VERIFY-INVARIANTS]`

A change that violates one of these invariants is wrong, regardless of what else it achieves.

### Verifier-Neutral Core and UI `[VERIFY-INVARIANTS-NEUTRAL]`

Nothing in `lspkit_server::verify`'s wire model, `VerificationService`, or `@nimblesite/lsp-profiler-ui` (`verify` export) branches on a hardcoded verifier ID to unlock UI chrome. Every action, icon, and empty state derives strictly from `VerifierCapabilities` and structured wire data ([LSP-VERIFY-INVARIANTS]).

### Soundness-First Verdict and Freshness `[VERIFY-INVARIANTS-SOUNDNESS]`

- Missing evidence, unsolved holes (`?`, `sorry`, `admit`), axiom declarations, custom axiom dependencies, `out of fuel`, timeouts, unsupported constructs, and tool errors NEVER classify or aggregate as `Proved` — they resolve to `Failed` or `Unknown { reason }` ([LSP-VERIFY-VERDICT]).
- `OutOfFuel` and `Timeout` are `Unknown` reasons everywhere in counts, aggregation, and CI gates (the UI may show a ⏱ icon, still counted under `unknown_count`).
- `Freshness` (`Current | Running | Stale`) is strictly separate from `Verdict`. A `Stale` or `Running` `Proved` verdict is NEVER shown or counted as currently proved ([LSP-VERIFY-FRESHNESS]).
- Model-only proofs (unlinked to compiled .NET code) and passing generated tests NEVER increment .NET method proof coverage ([VERIFY-PROOFS]).

### Rust Owns Computation; UI Renders and Forwards `[VERIFY-INVARIANTS-RUST-OWNERSHIP]`

Tool discovery, process execution, cancellation, timeouts, JSON/manifest parsing, verdict classification, aggregation, coverage math, and LSP projections live in Rust (`lspkit_server::verify` + SharpLsp's .NET bridge adapters). The VS Code extension renders reactive Signals and forwards `workspace/executeCommand` requests.

### One Root of Signals Per Tier `[VERIFY-INVARIANTS-STATE]`

All mutable verification state lives in `HostState` (`src/sharplsp/src/host_state.rs`) on the Rust host and in `App` (`src/editors/vscode/src/app.ts`) / `VerifyStore` (`@nimblesite/lsp-profiler-ui` (`verify` export)) in VS Code ([SHARPLSP-ARCHITECTURE-STATE]). Module-level mutable state is forbidden.

### Centralized Path Handling `[VERIFY-INVARIANTS-PATHS]`

All path resolution, normalization, comparison, extension checks, and URI conversions go strictly through `lspkit::path` (in `lspkit_server::verify`), `src/sharplsp/src/paths.rs`, and `src/editors/vscode/src/paths.ts` ([SHARPLSP-ARCHITECTURE-PATHS]).

### Zero-Footprint Default `[VERIFY-INVARIANTS-FOOTPRINT]`

Opening a workspace with no matching proof/manifest files and no `[verify]` config spawns zero verifier processes and writes zero files ([SHARPLSP-WORKSPACE-FOOTPRINT]).

### Process Containment and Trust `[VERIFY-INVARIANTS-SAFETY]`

Every verifier child runs with a bounded timeout, explicit process termination on drop or `$/cancelRequest` (`-32800`), `MURO_NO_UPDATE_CHECK=1` for Muro (zero ambient network calls), and never executes workspace-configured binary paths in an untrusted VS Code workspace (`UNTRUSTED_WORKSPACE`, `-32015`).

### Upstream `lspkit` Boundary `[VERIFY-INVARIANTS-LSPKIT]`

`lspkit` owns the verifier-neutral core (`crates/lspkit-server/src/verify` + `packages/lsp-profiler-ui/src/verify` + `docs/models/verify.td` + `proofs/VerificationState.lean`), published to crates.io and npm FIRST. SharpLsp depends on published `lspkit_server::verify` and `@nimblesite/lsp-profiler-ui` (`verify` export) only — never path dependencies, submodules, or duplicated core models. Neither ships as its own package: lspkit adds no new crates or npm names ([SHARPLSP-ARCHITECTURE-NO-NEW-PACKAGES]) and no feature flags ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS]). SharpLsp keeps exclusively the .NET bridges (`LeanTesting`, `LeanCIL`, `Sizzle`), Solution Explorer, Test Explorer, F#/C# CodeLens, Add Formal Verification wizard, and `.muro` language support.

---

## Architecture `[VERIFY-ARCHITECTURE]`

```mermaid
flowchart LR
    subgraph EDITOR["VS Code Extension"]
        VUI["@nimblesite/lsp-profiler-ui verify<br/>Proof Explorer · Badges · Gutter · Status Bar"]
        SE["SharpLsp Solution Explorer<br/>proof folders &amp; live badges"]
        TE["SharpLsp Test Explorer<br/>Muro F#/C# tests + Go to Proof"]
        WIZ["SharpLsp Setup Wizard<br/>F# first · tool detection"]
    end

    subgraph HOST["Tier 1 — SharpLsp Rust Host"]
        VH["VerifyHost<br/>executeCommand · cancellation · config"]
        SVC["lspkit_server::verify::VerificationService<br/>(published crate from lspkit)"]
        subgraph CORE["Built-in lspkit_server::verify Adapters"]
            MURO["MuroAdapter (v0.28.23)"]
            LEAN["LeanAdapter (batch + audit)"]
        end
        subgraph DOTNET["SharpLsp .NET Bridge Adapters"]
            LT["LeanTestingAdapter (F# + C#)"]
            LCIL["LeanCilAdapter (F# + C#)"]
            SIZ["SizzleAdapter (C#-only)"]
        end
    end

    VUI & SE & TE & WIZ -- "workspace/executeCommand<br/>sharplsp.lspVerify.*" --> VH
    VH -- "publishDiagnostics · codeLens · codeAction<br/>sharplsp/verify/stateChanged" --> VUI & SE & TE
    VH --> SVC
    SVC --> MURO & LEAN & LT & LCIL & SIZ
```

### LSP Mapping `[VERIFY-ARCHITECTURE-LSP]`

| Need | Standard LSP Mechanism |
|---|---|
| Discover verification | `executeCommandProvider.commands` lists every `sharplsp.lspVerify.*` command; live verifiers, availability and versions come from `sharplsp.lspVerify.capabilities` (`VerifyCapabilities`). Availability depends on `[verify]` tool paths and Workspace Trust, which load after `initialize`, so `initialize` advertises no verifier list and probes no tool |
| Every verification operation | `workspace/executeCommand` with `sharplsp.lspVerify.<action>` and one JSON params object |
| Proof failures, holes, axiom deps, drift, protocol mismatches | `textDocument/publishDiagnostics` for proof files on every state push, `source` = verifier ID, cleared on `didClose` (with `relatedInformation` for protocol parties & linked .NET methods); C# and F# files keep the compilers' diagnostics, lenses and actions |
| Live per-declaration status & jumps | `textDocument/codeLens` (`✓ Proved`, `✗ Failed`, `? Unknown`, `⏱ Out of Fuel`, `↗ Go to Proof`, `▶ Run Generated Tests`) |
| Quick follow-up actions | `textDocument/codeAction` (`Verify File`, `Generate F#/C# Tests`, `Open Linked Proof`) |
| Live state push | `lspVerify/stateChanged` notification carrying `VerificationWorkspaceReport` |
| Cancellation | `$/cancelRequest` → `-32800` + immediate child process termination |

---

## Wire Model & Status Semantics `[VERIFY-MODEL]`

The single source of truth for all verification wire types is `lspkit`'s `docs/models/verify.td` and `docs/models/verify-methods.json` ([LSP-VERIFY-WIRE]). SharpLsp imports the generated Rust types from the published `lspkit_server::verify` crate and the generated TypeScript types from `@nimblesite/lsp-profiler-ui` (`verify` export) (zero duplicated wire models in SharpLsp).

### Verdict and Freshness Model `[VERIFY-MODEL-STATUS]`

Verdict and lifecycle freshness are **two independent types** everywhere (Lean proof, `verify.td`, Rust, TypeScript, and UI):

| Type | Variants | Rules |
|---|---|---|
| `Verdict` | `Proved` · `Failed` · `Unknown { reason }` | `reason ∈ { MissingEvidence, Hole, AxiomDependency, OutOfFuel, Timeout, Unsupported, ToolError }`. `OutOfFuel` and `Timeout` are `Unknown` everywhere in counts, aggregation, and CI gates (the UI may render a ⏱ icon). |
| `Freshness` | `Current` · `Running` · `Stale` | An edit immediately retires freshness to `Stale`. A `Stale` or `Running` `Proved` verdict is NEVER shown or counted as currently proved (`isEffectiveProved v f ↔ v = Proved ∧ f = Current`). |

### Command Catalogue `[VERIFY-MODEL-COMMANDS]`

All commands are exposed via `lspkit_server::verify` under the `sharplsp.lspVerify.*` prefix ([LSP-VERIFY-WIRE-METHODS]):

| Command ID | Params | Result | Purpose |
|---|---|---|---|
| `sharplsp.lspVerify.capabilities` | `{}` | `VerifyCapabilities` | List registered verifiers, capabilities, extensions, and availability |
| `sharplsp.lspVerify.detectTools` | `DetectToolsParams` | `ToolDetectionReport` | Probe installed toolchains, versions, install hints, and workspace proof files |
| `sharplsp.lspVerify.verifyFile` | `VerifyFileParams` | `VerificationFileReport` | Verify one proof file or bridged .NET source file |
| `sharplsp.lspVerify.verifyWorkspace` | `VerifyWorkspaceParams` | `VerificationWorkspaceReport` | Verify all active proof files and .NET code bridges in the workspace |
| `sharplsp.lspVerify.generateTests` | `GenerateTestsParams` | `GeneratedArtifactReport` | Emit F# (`--backend fsharp-test`), C# (`--backend csharp-test`), or Lean 4 (`--backend lean`) artifacts |

### Error Codes `[VERIFY-MODEL-ERRORS]`

Uses `lspkit_server::verify`'s canonical error codes ([LSP-VERIFY-ERRORS]): `-32010` (`OTHER`), `-32011` (`VERIFIER_NOT_FOUND`), `-32012` (`TOOL_MISSING`), `-32013` (`CAPABILITY_UNSUPPORTED`), `-32014` (`TIMEOUT`), `-32015` (`UNTRUSTED_WORKSPACE`), `-32602` (`INVALID_PARAMS`), `-32800` (`REQUEST_CANCELLED`).

---

## Configuration `[VERIFY-CONFIG]`

Configuration follows `[CONFIG-RESOLUTION]`: `sharplsp.toml` `[verify]` table plus VS Code `sharplsp.verify.*` settings.

```toml
[verify]
# Active verifiers. Empty = auto-detect from workspace files (off when none exist).
verifiers = []
# Re-verify open proof files automatically on save.
verify_on_save = true
# Default timeout per file verification in seconds.
timeout_secs = 30
# Also generate tests on each run, in every system that can.
generate_tests_on_verify = false

[verify.paths]
# Optional: <verifier id> = "<executable>" for a tool that is not on PATH
# (ignored in untrusted workspaces). Any registered verifier ID is valid.

[verify.options.muro]
# Options only one system understands live under its own ID ([VERIFY-GENERIC-SETTINGS]).
fuel = 2000
```

- **Auto-activation rule:** Every verifier is **off by default** when no matching proof/manifest files exist and `[verify].verifiers` is unset. When matching files exist, the verifier that handles them activates automatically.
- **Workspace Trust:** `sharplsp.verify.paths` (one map of verifier ID to executable) is listed in `package.json` `capabilities.untrustedWorkspaces.restrictedConfigurations`.

---

## Verifier Adapters `[VERIFY-ADAPTERS]`

Every backend sits behind the same `VerifierBackend` trait and all are equal ([VERIFY-GENERIC]). Lean 4 and Muro ship in `lspkit_server::verify`; SharpLsp registers **LeanTesting** and **Osprey**, and later systems the same way. Each one's settings and docs land in the same pull request as its working, tested and verified backend ([SHARPLSP-ARCHITECTURE-NO-HALF-BAKED]).

### Lean 4 Batch Adapter (via `lspkit_server::verify`) `[VERIFY-ADAPTERS-LEAN]`

Provided by `lspkit-server`'s `verify` module ([LSP-VERIFY-ADAPTER-LEAN]): runs `lean --json` / `lake build` and enforces a strict soundness audit rejecting `sorry`, `admit`, and custom `axiom` declarations (`Verdict::Unknown { reason: Hole | AxiomDependency }`, never `Proved`). No home-grown infoview in v1.

### LeanCIL Adapter (SharpLsp-owned, F# + C#) `[VERIFY-ADAPTERS-LEANCIL]`

- **Discovery:** Activates when `leancil` is configured/installed or `verified.json` artifacts exist beside compiled F# or C# projects.
- **Verification:** Reads `verified.json` reports and runs `leancil` verification against compiled Release `.dll` assemblies, mapping proved/failed CIL methods back to F# and C# source spans. Operates on CIL bytecode, so F# and C# are equally supported. LeanCIL produces proofs (no SMT counterexamples).

### LeanTesting Bridge Adapter (SharpLsp-owned) `[VERIFY-ADAPTERS-LEANTESTING]`

- **Discovery:** Activates when `leantesting.json` or `laws-manifest.json` exists in the workspace; locates `leantesting` in configured path / `PATH` / `~/.dotnet/tools`.
- **Code ↔ Proof Coverage:** Parses `laws-manifest.json`, `method_inventory.json`, `method_coverage_baseline.json`, and `conformance_vectors.json` directly in Rust.
- **Obligations & Links:** Maps each law to a `VerificationObligation` carrying its `CodeBridgeLink` (source method + Lean theorem span), flagging drifted anchors (`LT0002`), unproved methods in the coverage denominator, and `sorry`/custom axiom violations.
- **Lean re-checks every law:** `laws-manifest.json` is only a record. The backend builds each law's module with the project's own `lake` and asks Lean for the theorem's axioms on every run, so `Proved` never rests on the file. This runs the project's Lake configuration, so it needs a trusted workspace.
- **Verdicts:** a broken source contract → `Failed`; source changed since the inventory → `Unknown { reason: MissingEvidence }` and a drifted link; a branching method no law covers → its own `Unknown` row at the method.
- **Languages:** The tool's method inventory reads `*.cs` only, so method coverage and `LT` diagnostics are **C#-only**. The UI says so and never reports an F# coverage figure.

### Muro Adapter (via `lspkit_server::verify`, pinned `v0.28.23`) `[VERIFY-ADAPTERS-MURO]`

Provided by `lspkit-server`'s `verify` module ([LSP-VERIFY-ADAPTER-MURO]), verified against **Muro `v0.28.23`** ([GitHub release](https://github.com/murolang/muro/releases/tag/v0.28.23), [Hex](https://hex.pm/packages/muro)):

- Runs `muro check --json [--fuel N] <file.muro>` with `MURO_NO_UPDATE_CHECK=1`, parsing schema `muro.check/v1` ([manual/check-json.md](https://github.com/murolang/muro/blob/v0.28.23/manual/check-json.md)).
- Maps `meet` divergence and `choreography` branch `parties` (`{name, side, range}`) to LSP diagnostic `relatedInformation`.
- Runs `muro emit <file.muro> --backend fsharp-test [--impl Module]` ([manual/fsharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/fsharp-test.md)) for F# projects and `--backend csharp-test [--impl Type]` ([manual/csharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/csharp-test.md)) for C# projects, indexing `DisplayName = "<file>:<line> <def>"` for Test Explorer Go to Proof Definition.
- Supports `muro emit <file.muro> --backend lean` ([manual/lean.md](https://github.com/murolang/muro/blob/v0.28.23/manual/lean.md)) for Lean 4 kernel double-checking.

### Osprey Adapter (SharpLsp-owned) `[VERIFY-ADAPTERS-OSPREY]`

Osprey ([ospreylang.dev](https://www.ospreylang.dev/docs/proofs/formal-verification/)) states promises above ordinary functions and refuses to compile code that could break them. Verified against `osprey 0.51.1`.

- **Discovery:** `.osp` and `.ospml` files. The project is the nearest `osprey.toml` at or above the file.
- **Obligations:** each `@bound`, `@requires` and `@ensures` promise (`types=bounded`) and each `theorem` (`types=dependent`, checked by Osprey's proof kernel).
- **Verification:** runs `osprey <project> --check`, never `osprey <file> --check`: a single-file check reports `ok` for promises the project check refuses ([osprey#839](https://github.com/Nimblesite/osprey/issues/839), [osprey#781](https://github.com/Nimblesite/osprey/issues/781)).
- **Verdicts:** `bounded/out-of-range` and `dependent/kernel` → `Failed`, at the reported position. `bounded/unknown` → `Unknown { reason: MissingEvidence }`. A promise is `Proved` only when the project check passes **and** the file's `types=` header names the checker that reads it; a promise with no such header is `Unknown { reason: Unsupported }`, because Osprey ignores it silently.
- **Limits, stated in the UI:** proofs are about Osprey code, so they are listed under **Not linked to code** until Osprey can name a .NET method ([osprey#841](https://github.com/Nimblesite/osprey/issues/841)), and no tests are generated yet ([osprey#840](https://github.com/Nimblesite/osprey/issues/840)). The checkers need a checkout until they can be installed ([osprey#837](https://github.com/Nimblesite/osprey/issues/837)). A JSON report ([osprey#838](https://github.com/Nimblesite/osprey/issues/838)) will replace reading the text diagnostics.

### Sizzle Adapter (SharpLsp-owned, C#-only) `[VERIFY-ADAPTERS-SIZZLE]`

- **Discovery:** Activates for C# (`net11.0`) projects referencing `Sizzle.Sdk` / `Sizzle.Contracts` (`[Verify]`, `Spec.Requires`, `Spec.Ensures`, `[Transition]`) or when `sizzle` is installed ([simon-ai-labs/sizzle](https://github.com/simon-ai-labs/sizzle), pilot `0.1.0-pilot.1`). **C#-only** — never offered or claimed for F# files.
- **Verification:** Runs `dotnet build -c Release`, reads `obj/sizzle/net11-release/result.json` (schema 3) and maps each result onto its C# method span:
  - `SIZ2001` / `SIZ2002` (refuted against compiled DLL) → `Verdict::Failed` with a verifier-supplied `CounterexampleWitness` showing concrete inputs, expected value, and actual DLL output.
  - `SIZ3001` / `SIZ3002` (proof open, or a resource limit reached) → `Verdict::Unknown { reason: MissingEvidence | OutOfFuel }`.
  - `SIZ1101` (method outside the CIL model) → `Verdict::Unknown { reason: Unsupported }`.
  - `SIZ40xx` (evidence missing, mismatched or altered) → `Verdict::Unknown { reason: ToolError }`.

---

## VS Code & Editor UI `[VERIFY-UI]`

Every VS Code UI surface projects reactive Signals from `App` and `@nimblesite/lsp-profiler-ui`'s `verify` export's `VerifyStore` ([VSCODE-REACTIVITY-STATE]).

### Proof Explorer Sidebar View `[VERIFY-UI-EXPLORER]`

Mounted from `@nimblesite/lsp-profiler-ui` (`verify` export) under `sharplsp-explorer` (`sharplsp.verify.explorer`):

- **Starts from the user's code** ([VERIFY-GENERIC-CODE]): **Project** → **Method** → **Guarantee**, for C# and F# alike. Each guarantee shows its verdict and, in muted text, the system that checked it. Results from several systems for one method sit together under that method.
- Proofs not linked to code are listed after the projects under **Not linked to code**, so a model proof is never mistaken for a guarantee about the program.
- Verdict + freshness glyphs: `✓` only when `Verdict::Proved` AND `Freshness::Current`; `✗` for `Failed`; `⏱` for `Unknown(OutOfFuel | Timeout)` (still counted as Unknown); `?` for other `Unknown`; `⟳` for `Running`; dimmed stale state for `Stale`.
- Toolbar: **Verify All** and **Add a Guarantee…**. Nothing else.

### Solution Explorer Badges & Proof Files `[VERIFY-UI-SOLUTION-EXPLORER]`

- Proof files (every extension and manifest name the host's `VerifierInfo` lists) beside a `.fsproj` or `.csproj` appear under a `Proofs` node inside their project in Solution Explorer.
- Reactive `FileDecorationProvider` from `@nimblesite/lsp-profiler-ui` (`verify` export) paints live proof badges on proof files and bridged F#/C# files (immediately retiring `✓` on edit when freshness becomes `Stale`).

### In-Editor Decorations & CodeLens `[VERIFY-UI-DECORATIONS]`

- **Gutter icons:** Per-declaration shield/check/cross/clock/question icons on proof files and bridged F#/C# methods, updated reactively from `VerifyStore`.
- **CodeLens:** Status and navigation lenses above proof declarations and bridged F#/C# methods (`✓ Proved`, `✗ Failed`, `⏱ Unknown (Out of Fuel)`, `? Unknown`, `↗ Open Linked Proof`, `▶ Run Generated F#/C# Tests`). Model-only proofs clearly state *"model only"*.

### Guided "Add Formal Verification" Wizard `[VERIFY-UI-WIZARD]`

Invoked via `sharplsp.verify.add` (Command Palette, right-click in a C# or F# editor, Solution Explorer right-click on any `.fsproj`/`.csproj`, or Proof Explorer welcome view):

1. **What do you want to guarantee?** Invoked on a method, file or project, that answer is already known and this step is skipped. Otherwise the user picks one of their C# or F# projects.
2. **How?** One list of the systems that support that language, from the host's `VerifierInfo`: name, one plain sentence on what it is good for, and "Installed" or "Set up". Nothing is preselected ([VERIFY-GENERIC-NEUTRAL]).
3. **Done.** The host writes that system's starter, enables it, verifies it and opens the proof beside the code. A missing tool gets one **Set Up** action with the backend's own install step, never a dead end.

The host owns the starter and the `sharplsp.toml` edit, so every editor offers the same wizard for every system and names none ([VERIFY-GENERIC-NO-IDS]):

`sharplsp/verify/add {workspaceRoot, projectPath, verifier}` → `{configPath, verifiers, verifyFile, openFile, created}`

- `projectPath` is the chosen `.fsproj` or `.csproj`; `verifier` is one `VerifierInfo.id`. The editor then verifies `verifyFile` and opens `openFile` beside the code.
- The starter goes under the project's folder and is a real, checkable proof. A file that already exists is kept and opened, never overwritten; `created` lists only what this request wrote.
- It updates the configuration the host actually loads (the nearest `sharplsp.toml` at or above the workspace root, or a new one at the root) as a TOML document, so comments, spacing, dotted or inline `verify` keys and every other table survive. It adds the verifier once and validates the whole result before writing.
- It is all or nothing: if any write fails, everything this request created is removed and the configuration is unchanged. An untrusted workspace is refused before anything is written ([VERIFY-INVARIANTS-SAFETY]).

### Test Explorer Linkage `[VERIFY-UI-TEST-EXPLORER]`

- Generated F# (`--backend fsharp-test`) and C# (`--backend csharp-test`) xUnit test files and LeanTesting `[LeanVectors]`/`[VerifiesLaw]` tests are discovered by `SharpLspTestController`.
- Each generated Muro test parses `DisplayName = "<file>:<line> <def>"` to provide **Go to Proof Definition** directly back to the `.muro` equation line. Passing generated tests never increment formal proof counts.

### Muro Language Support `[VERIFY-UI-MURO-LANG]`

A grammar, not a preference: Lean 4 has its own VS Code extension that colours `.lean` files; Muro has none, so SharpLsp registers one. Registers the `muro` language ID (`.muro`), language configuration (`--` comments, brackets), and TextMate grammar for Muro keywords and dependent-type syntax (`def`, `data`, `spec`, `run`, `evidence`, `session`, `conform`, `meet`, `choreography`, `family`, `temporal`, `axiom`, `param`, `import`, `match`, `rewrite`, `refl`, `?`, `Π`, `λ`, `→`, `≡`).

### Status Bar Indicator `[VERIFY-UI-STATUS]`

Mounted from `@nimblesite/lsp-profiler-ui` (`verify` export): displays live verification totals (`Proved` / `Failed` / `Unknown`, counting only `Freshness::Current` proofs in `Proved`), hidden when no verifier is active in the workspace.

### Deferred: Multi-Tab Proof Workbench `[VERIFY-UI-WORKBENCH]`

Design proposals for a five-tab Proof Workbench webview (live cursor proof state, obligations/coverage dashboard, protocol trace stepper, interactive query console, artifacts view) are documented in [docs/designs/verification/README.md](../designs/verification/README.md) and **explicitly deferred beyond v1** per [RULINGS.md](../designs/verification/RULINGS.md) R2. Core v1 value ships via standard LSP (diagnostics, CodeLens, code actions) plus the Proof Explorer, Solution Explorer badges, Test Explorer linkage, and lightweight obligation inspection.

---

## Deferred (Post-v1) `[VERIFY-DEFERRED]`

The following providers and interactive IDE features are evaluated and explicitly deferred to post-v1 milestones (tracked in [FORMAL-VERIFICATION-PLAN.md](../plans/FORMAL-VERIFICATION-PLAN.md)):

- **CsVerify** ([ashalkhakov/CsVerify](https://github.com/ashalkhakov/CsVerify)): ATS (*Applied Type System* / Xanadu)-inspired formal verification for plain **C#** (`CsVerify.Spec` with `Spec.Requires`/`Spec.Ensures`/`Spec.Invariant`/`Spec.Decreases`, linear views, Roslyn analyzers, Boogie + Z3 backend, optional `dotnet csverify erase`). C#-only; deferred until evaluated end-to-end.
- **Rocq / Coq** (`coq-lsp` / `vsrocqtop`), **Dafny** (`dafny verify` / `dafny translate cs`), and **F\*** (`fstar.exe --ide`): deferred: each arrives as one more backend behind the same generic UI ([VERIFY-GENERIC]).
- **Interactive prover chrome:** Tactic frontier stepping (`StepForward`/`StepBackward`/`VerifyToCursor`), home-grown Lean infoview, interactive query console, Muro trace stepper (`muro trace`) and hole synthesis (`muro fill`), and the five-tab Proof Workbench webview (`[VERIFY-UI-WORKBENCH]`).

---

## Formal Verification of the Verification Engine `[VERIFY-PROOFS]`

1. **Verifier-neutral state machine (`lspkit/proofs/VerificationState.lean`, `[LSP-VERIFY-PROOFS]`):** Formally proves soundness of `classifyObligation` (32 inputs), commutative/associative `aggregateVerdicts` and `aggregateFreshness`, `isEffectiveProved`, `applyResult` generation monotonicity, and `markStaleOnEdit`. Emits `docs/models/verification-state-conformance.json` checked exhaustively by `crates/lspkit-server/src/verify`'s Rust CI test (failing CI on any drift between Lean and Rust).
2. **.NET code-bridge invariants ([src/proofs/VerificationState.lean](../../src/proofs/VerificationState.lean)):** Built by `lake build --wfail` in `make _proofs-lean`, so a `sorry` (only a warning to plain `lean`) fails CI; then [src/proofs/AxiomAudit.lean](../../src/proofs/AxiomAudit.lean) fails CI when any declaration of any `src/proofs` model rests on an axiom beyond `propext`, `Classical.choice` and `Quot.sound` (`sorryAx` included), or when a model file is not imported by the audit. It proves:
   - `stale_never_effectively_proved` and `running_never_effectively_proved`;
   - `model_only_never_increases_method_coverage` and `adding_model_only_preserves_method_count`;
   - `generated_test_never_increases_method_coverage` and `adding_generated_test_preserves_method_count`;
   - `drifted_bridge_never_counts_proved` and `mismatched_revision_never_counts_proved`;
   - `method_coverage_iff`: an evidence item increments .NET method coverage if and only if `verdict = proved ∧ freshness = current ∧ origin = bridgedMethod false true`.

---

## Testing `[VERIFY-TESTING]`

- **Lean 4 proofs & conformance:** `make _proofs-lean` compiles `src/proofs/VerificationState.lean` with zero warnings; `lspkit` CI verifies `crates/lspkit-server/src/verify` against the Lean-emitted 32-row + 220-multiset conformance table.
- **SharpLsp Rust .NET bridge & host tests:**
  - Real **LeanTesting** manifest (`laws-manifest.json`, `method_inventory.json`, `conformance_vectors.json`) coverage and `LT0002` drift tests on F# and C# fixtures.
  - Real **LeanCIL** `verified.json` mapping onto compiled F# and C# methods.
  - Real **Sizzle** `SIZ2001`/`SIZ2002` counterexample witness parsing and `SIZ3001` unproved handling on C# fixtures (and verification that Sizzle never activates on F#).
  - The [VERIFY-GENERIC-TESTING] suite, parameterised over every system × F# and C#, plus a check that editor code names no verifier ([VERIFY-GENERIC-NO-IDS]).
  - Real **Lean 4** and **Muro** end-to-end host routing, `[verify]` config validation, cancellation (`-32800`), and untrusted-workspace path rejection (`-32015`).
- **VS Code E2E tests (registered in `test-chunks.json`):**
  - Command registration, EN/JA/ZH localization completeness, Workspace Trust `restrictedConfigurations`, `.muro` language registration, and zero-footprint idle behavior.
  - Real F# (`.fsproj`) and C# (`.csproj`) solution E2E, run once per system: Add Formal Verification wizard → scaffold → verify → break → observe `Failed` in Proof Explorer, Solution Explorer badges, Diagnostics & CodeLens → edit → observe immediate `Stale` retirement → fix → re-verify → `Proved` → jump between code and proof. Systems that generate tests also run them in Test Explorer and jump back to the proof.
