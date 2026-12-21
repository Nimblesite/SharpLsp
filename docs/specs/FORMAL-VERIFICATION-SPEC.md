# Formal Verification Editor & Multi-Verifier Specification `[VERIFY]`

**Status:** active · **Issues:** #717, [lspkit#82](https://github.com/Nimblesite/lspkit/issues/82) · **Plan:** [FORMAL-VERIFICATION-PLAN.md](../plans/FORMAL-VERIFICATION-PLAN.md) · **Wire model:** [verify.td](../../src/models/verify.td) · **State proof:** [VerificationState.lean](../../src/proofs/VerificationState.lean)

---

## Overview `[VERIFY-OVERVIEW]`

SharpLsp brings **interactive, multi-language formal verification** to F# and C# projects in every editor, without tying users or projects to a single proof assistant. A workspace can enable any combination of verifiers — **Muro**, **Lean 4**, **LeanTesting**, **LeanCIL**, **Rocq (Coq)**, **Dafny**, **F\***, and **CsVerify / inline .NET contracts** — behind one verifier-neutral architecture modeled directly on `lsp-profiler` ([PROFILER-SHARED-LIBRARY]) and designed for extraction into `lspkit`'s `lsp-verify` crate and `@nimblesite/lsp-verify-ui` package ([LSPKIT-CONSOLIDATE-UPSTREAM]).

**F# comes first.** Every interactive flow, wizard default, starter scaffold, generated-test integration, and E2E test suite treats F# as a primary language alongside C#.

Unlike a read-only diagnostic list, SharpLsp provides a **fully interactive proof editing environment**: live cursor-driven Proof State (goals, hypotheses, expected types, pinning, pause, goal diffs), checked-frontier stepping for tactic provers, one-click hole synthesis (`?` / `sorry` / `admit`), structured counterexample trace inspection, interactive protocol/choreography diagrams and trace steppers, a live query/evaluator console, bidirectional .NET code ↔ proof coverage tracking, Test Explorer integration with Go to Definition back to proof equations, and a guided **Add Formal Verification** wizard.

---

## Ecosystem Investigation & Taxonomy `[VERIFY-ECOSYSTEM]`

Formal verification tools in the .NET ecosystem fall into four distinct architectural roles. Treating them as one flat bucket produces a broken UX; classifying them by **capabilities** lets one unified workbench present each verifier's full strength cleanly.

| Verifier / Tool | Role | Source & Manifests | Interactive Capabilities | F# & C# Integration |
|---|---|---|---|---|
| **Muro** (`muro`, v0.28.24+) | Dependently typed spec/run/evidence + protocol language | `.muro`, `muro.toml` | `muro check --json` (`muro.check/v1`), `muro lsp` (hover holes, defs, symbols), `muro fill` (hole search), `muro synth`, `muro trace` (session/choreography stepper + generator), `muro mutate`, `--backend mermaid` / `family-json` | Emits xUnit tests directly for **both F# (`--backend fsharp-test`) and C# (`--backend csharp-test`)**, plus Lean 4 kernel cross-checks (`--backend lean`). |
| **Lean 4** (`lean --server`, `lake`) | Interactive dependently typed tactic prover | `.lean`, `lakefile.toml` / `lakefile.lean` | Live cursor-driven goal/tactic state (`$/lean/plainGoal`, `$/lean/plainTermGoal`), interactive subexpressions, `"Try this"` tactic edits, `#check`/`#eval`, pinning, kernel axiom audit (rejects `sorry` and non-standard axioms) | Proves algorithms, invariants, and state machines (e.g., SharpLsp's own `src/proofs/*.lean`); pairs with **LeanTesting** and **LeanCIL** to bind proofs to .NET code. |
| **LeanTesting** (`Soltes.LeanTesting.*`) | **Code-Bridge & Conformance Provider** (not a separate proof language) | `leantesting.json`, `laws-manifest.json`, `conformance_vectors.json`, `[LeanLaw]` / `[LeanVectors]` / `[VerifiesLaw]` | Method-level proof coverage & ratchet, drift diagnostics (`LT0001`–`LT0004`), vector replay & JSON-lines Lean differential oracle fuzzing, bidirectional Go to Proof ↔ Implementation | **Distinct UX layer over Lean 4** (generalized as `code_bridge` capability): links compiled F#/C# methods to Lean theorems, surfaces coverage/drift in the Proof Workbench and CodeLens, and runs conformance/oracle suites in Test Explorer. |
| **LeanCIL / Sizzle** (`leancil`, `sizzle`) | Compiled-CIL binary verifier (Lean 4 over `.dll` IL) | `.dll` + `.lean` + `verified.json` + `[Rule]`/`[Requires]`/`[Ensures]` | Extracts CIL for any .NET method, reports extraction blockers inline, scaffolds proof holes (`leancil new-proof`), watches builds (`leancil watch`), kernel-replays proofs | Verifies **both F# and C#** because extraction operates on compiled .NET CIL bytecode. |
| **Rocq / Coq** (`coq-lsp`, `vsrocqtop`) | Interactive tactic prover (CIC) | `.v`, `_CoqProject`, `dune` | Checked **proof frontier** (`Step Back`, `Step Forward`, `Verify to Cursor`), continuous & manual modes, Goals + Shelf + Admitted panes, interactive `Search`/`Check`/`About`/`Print` queries, tactic timings | Standalone formal models alongside `.fsproj`/`.csproj`, linked via manifest anchors or extracted specs. |
| **Dafny** (`dafny server`, `dafny`) | SMT-backed verification-aware language (Z3/Boogie) | `.dfy`, `dfyconfig.toml` | Continuous verification, per-assertion gutter status, structured **counterexample traces** (`dafny/counterExample`), resource/rlimit reporting, split-assertion isolation | Compiles directly to C# (`dafny translate cs`), directly callable from F# and C# projects. |
| **F\*** (`fstar.exe --ide`) | Dependently typed ML-family language (Z3 + tactics) | `.fst`, `.fsti` | Incremental chunked `--ide` JSON protocol (`push`/`pop`/`cancel`/`lookup`), checked frontier, SMT obligations + tactic goals | Direct ML sibling of F#; natural specification language for F# teams. |
| **CsVerify / .NET Contracts** | Inline Roslyn/FCS + SMT verifier | `.fs`, `.cs` (`[Requires]`/`[Ensures]`/`[Invariant]`) | Inline method contract verification, counterexample variable assignments, zero separate proof language required | Native to existing F# and C# files. |

### Answering the LeanTesting Question `[VERIFY-ECOSYSTEM-LEANTESTING]`

`wieslawsoltes/LeanTesting` is **not** a competing proof language and **not** a duplicate of Muro. It provides a complementary **Code-Bridge & Differential Conformance UX**:

1. **Muro** writes self-contained `.muro` specs, executable `run` definitions, explicit affine proofs, and session/choreography protocols, then generates F#/C# xUnit tests (`--backend fsharp-test` / `--backend csharp-test`) or Lean 4 files.
2. **LeanTesting** keeps hand-written, performance-tuned .NET code and a **Lean 4** proof suite synchronized via `laws-manifest.json`, compile-time `[LeanLaw]` anchor diagnostics (`LT0001`–`LT0004`), proof-coverage ratchets, and xUnit vector/oracle differential tests (`[LeanVectors]`, `[VerifiesLaw]`).

In SharpLsp, LeanTesting sits behind the same verifier-neutral model by advertising the `code_bridge`, `axiom_audit`, and `code_generation` (conformance vectors/oracle) capabilities. Any verifier that emits a symbol↔theorem manifest (LeanTesting, LeanCIL, Muro `--impl`) lights up the exact same **Proof Coverage Matrix**, **Drift Diagnostics**, **Side-by-Side Implementation ↔ Proof view**, and **Test Explorer** linkage in the UI.

---

## Hard Invariants `[VERIFY-INVARIANTS]`

A change that violates one of these invariants is wrong, regardless of what else it achieves.

### Verifier-Neutral Core and UI `[VERIFY-INVARIANTS-NEUTRAL]`

Nothing in the wire model, the Rust `VerificationService`, or the editor UI branches on a hardcoded verifier ID to unlock UX chrome. Every tab, button, gutter badge, and empty state is derived strictly from `VerifierCapabilities` and structured data returned by the host.

### Soundness-First Status Aggregation `[VERIFY-INVARIANTS-SOUNDNESS]`

Missing evidence, an unsolved hole (`?`, `sorry`, `admit`), `out of fuel`, a solver timeout, a custom axiom dependency, or an unchecked declaration MUST NEVER be aggregated or displayed as `Proved`. Every such case resolves to `Unknown` or `Failed` (formally proved in [VERIFY-PROOFS]).

### Rust Owns Computation; UI Renders and Forwards `[VERIFY-INVARIANTS-RUST-OWNERSHIP]`

Tool discovery, process execution, cancellation, timeouts, JSON/LSP parsing, status aggregation, proof coverage math, frontier tracking, and diagnostic synthesis live in Rust (`src/sharplsp/src/verify/`). The editor UI renders Signals and dispatches commands.

### One Root of Signals Per Tier `[VERIFY-INVARIANTS-STATE]`

All mutable verification state lives in `HostState` (`src/sharplsp/src/host_state.rs`) on the Rust host and in `App` (`src/editors/vscode/src/app.ts`) in the VS Code extension ([SHARPLSP-ARCHITECTURE-STATE]). Module-level mutable state is forbidden.

### Centralized Path Handling `[VERIFY-INVARIANTS-PATHS]`

All path resolution, normalization, comparison, extension checks, and URI conversions go strictly through `src/sharplsp/src/paths.rs` and `src/editors/vscode/src/paths.ts` ([SHARPLSP-ARCHITECTURE-PATHS]).

### Zero-Footprint Default `[VERIFY-INVARIANTS-FOOTPRINT]`

Opening a workspace with no proof files and no `[verify]` config spawns zero verifier processes and writes zero files ([SHARPLSP-WORKSPACE-FOOTPRINT]).

### Process Containment and Trust `[VERIFY-INVARIANTS-SAFETY]`

Every verifier child runs with a bounded timeout, explicit process-group cleanup on drop or `$/cancelRequest` (`-32800`), and never executes workspace-configured binary paths in an untrusted VS Code workspace.

### Webview Security and Accessibility `[VERIFY-INVARIANTS-WEBVIEW]`

The Proof Workbench webview enforces a per-render cryptographic nonce CSP (`default-src 'none'`), escapes embedded JSON (`<` → `\u003c`), uses zero `innerHTML` sinks for verifier output (DOM construction via `textContent` only), adapts natively to VS Code light/dark/high-contrast themes (`color-scheme`), and supports full keyboard navigation and ARIA semantics (`tablist`, `tabpanel`, `<search>`, live status region).

### Upstream `lspkit` Boundary `[VERIFY-INVARIANTS-LSPKIT]`

The wire model (`src/models/verify.td`), Rust `VerificationService` + `VerifierBackend` trait, and TypeScript Proof Workbench are isolated from SharpLsp-specific Roslyn/FCS internals so they migrate directly into `lspkit` (`crates/lsp-verify` and `packages/lsp-verify-ui`, [lspkit#82](https://github.com/Nimblesite/lspkit/issues/82)) once `lspkit` publishes them.

---

## Architecture `[VERIFY-ARCHITECTURE]`

```mermaid
flowchart LR
    subgraph EDITOR["VS Code / Editor UI (100% Reactive Signals)"]
        WB["Interactive Proof Workbench<br/>Infoview · Coverage · Trace · Query · Artifacts"]
        PE["Proof Explorer Tree View<br/>filterable by verifier &amp; status"]
        SE["Solution Explorer<br/>proof files &amp; live badges"]
        ED["Active Editor<br/>gutter icons · checked frontier · CodeLens · inlay hints"]
        TE["Test Explorer<br/>generated F#/C# tests + Go to Proof"]
        WIZ["Add Verification Wizard<br/>F# &amp; C# guided setup"]
    end

    subgraph HOST["Tier 1 — Rust LSP Host (src/sharplsp/src/verify/)"]
        VH["VerifyHost<br/>executeCommand · cancellation · notifications"]
        SVC["VerificationService<br/>sessions · generations · frontier · soundness aggregation"]
        subgraph BACKENDS["Pluggable VerifierBackend Adapters"]
            MURO["MuroAdapter<br/>check --json · lsp · fill · trace · emit"]
            LEAN["LeanAdapter<br/>lean --server · lake · axioms"]
            LT["LeanTestingAdapter<br/>laws-manifest · inventory · oracle"]
            LCIL["LeanCilAdapter<br/>extract · verify · blockers"]
            ROCQ["RocqAdapter<br/>coq-lsp / vsrocqtop · frontier"]
            DAFNY["DafnyAdapter<br/>dafny server · counterExample"]
            FSTAR["FStarAdapter<br/>fstar --ide · chunks"]
            CSVER["CsVerifyAdapter<br/>inline contracts · SMT"]
        end
    end

    WB & PE & SE & ED & TE & WIZ -- "workspace/executeCommand<br/>sharplsp.lspVerify.*" --> VH
    VH -- "sharplsp/verify/*<br/>publishDiagnostics · codeLens" --> WB & PE & SE & ED
    VH --> SVC
    SVC --> MURO & LEAN & LT & LCIL & ROCQ & DAFNY & FSTAR & CSVER
```

### LSP Mapping `[VERIFY-ARCHITECTURE-LSP]`

| Need | LSP Mechanism |
|---|---|
| Advertise mounted verifiers & capabilities | `InitializeResult.capabilities.experimental.lspVerify` (`VerifyCapabilities`) |
| Every verification operation | `workspace/executeCommand` with command `sharplsp.lspVerify.<area>.<action>` and one JSON params object |
| Proof failures, holes, drift, protocol mismatches | `textDocument/publishDiagnostics` (with `relatedInformation` for multi-party mismatches & cross-file anchors) |
| Live per-declaration status & quick actions | `textDocument/codeLens` (e.g. `✓ Proved`, `? Fill Hole`, `▶ Run Generated Tests`, `↗ Go to Proof`) |
| Inline goal/fuel/timing annotations | `textDocument/inlayHint` |
| One-click proof fixes & scaffolds | `textDocument/codeAction` (`Fill Hole`, `Increase Fuel`, `Scaffold Proof`, `Generate F#/C# Tests`) |
| Live verification progress & state push | `sharplsp/verify/progress` and `sharplsp/verify/stateChanged` notifications + `$/progress` |
| Request cancellation | `$/cancelRequest` → `-32800` + child process-group termination |

---

## Wire Model & Command Registry `[VERIFY-MODEL]`

The single source of truth for all verification wire types is [src/models/verify.td](../../src/models/verify.td), declared in `typeDiagram`.

`node src/build/vsix/verify-model.mjs` generates both:
- `src/sharplsp/src/verify/model_generated.rs` (Rust `serde` types)
- `src/editors/vscode/src/verify/model.generated.ts` (TypeScript readonly interfaces & unions)

`node src/build/vsix/verify-model.mjs --check` fails CI if either generated file drifts from `src/models/verify.td`.

### Core Status Lattice `[VERIFY-MODEL-STATUS]`

Every obligation, file summary, and workspace summary uses the exact status enum:

| Status | Meaning | Counts as Proved? |
|---|---|---|
| `Proved` | Kernel/checker accepted with zero holes, zero custom axioms, within resource bounds | **Yes** |
| `Failed` | Refuted, type error, protocol mismatch, counterexample found, or invalid axiom use in executable code | No |
| `Unknown` | Missing evidence, unsolved hole (`?`, `sorry`, `admit`), axiom-dependent proof, or unverified dependency | No |
| `OutOfFuel` | Solver timeout, rlimit exceeded, or reduction fuel exhausted (never `Proved`, never a definite refutation) | No |
| `Running` | Verification currently in flight for this document generation | No |
| `Stale` | Document edited past this obligation since the last check | No |

### Command Catalogue `[VERIFY-MODEL-COMMANDS]`

All server commands use the `sharplsp.lspVerify.*` prefix (migrating directly to `<prefix>.lspVerify.*` in `lspkit`):

| Command ID | Params | Result | Purpose |
|---|---|---|---|
| `sharplsp.lspVerify.capabilities` | `{}` | `VerifyCapabilities` | List registered verifiers, capabilities, file extensions, and tool availability |
| `sharplsp.lspVerify.detectTools` | `{ workspace_root?: String }` | `ToolDetectionReport` | Probe installed toolchains (`muro`, `lean`, `lake`, `leantesting`, `leancil`, `coq-lsp`, `dafny`, `fstar.exe`, `z3`), versions, install hints, and detected proof files |
| `sharplsp.lspVerify.verifyFile` | `VerifyFileParams` | `VerificationFileReport` | Verify one proof or bridged source file (with optional fuel/timeout overrides and unsaved buffer text) |
| `sharplsp.lspVerify.verifyWorkspace` | `VerifyWorkspaceParams` | `VerificationWorkspaceReport` | Verify all active proof files & code bridges in the workspace, filterable by verifier IDs |
| `sharplsp.lspVerify.proofState` | `ProofStateParams` | `ProofStateSnapshot` | Return live cursor-position proof goals, hypotheses, expected type, hole obligations, and frontier line |
| `sharplsp.lspVerify.stepFrontier` | `FrontierStepParams` | `FrontierStepResult` | Execute `StepForward`, `StepBackward`, `VerifyToCursor`, `VerifyAll`, or `Reset` on stepping provers |
| `sharplsp.lspVerify.fillHole` | `FillHoleParams` | `HoleFillResult` | Synthesize/fill a `?`/`sorry` hole (e.g. `muro fill`, tactic suggestion) and return a previewed text edit |
| `sharplsp.lspVerify.query` | `VerifierQueryParams` | `VerifierQueryResult` | Execute an interactive query (`#check`, `#eval`, `Search`, `muro run`, `muro mutate`, `leantesting verify`) |
| `sharplsp.lspVerify.traceStep` | `TraceStepParams` | `TraceStepResult` | Step or generate protocol/session/choreography NDJSON traces and return legal next transitions & diagram data |
| `sharplsp.lspVerify.generateTests` | `GenerateTestsParams` | `GeneratedArtifactReport` | Emit F# or C# xUnit tests (`muro emit --backend fsharp-test / csharp-test`), Lean 4 files, or conformance vectors |
| `sharplsp.lspVerify.scaffold` | `ScaffoldVerifyParams` | `ScaffoldVerifyResult` | Scaffold a starter proof file, `sharplsp.toml` `[verify]` entry, and optional F#/C# test linkage for a project |

### Error Codes `[VERIFY-MODEL-ERRORS]`

| Code | Name | Meaning |
|---:|---|---|
| `-32010` | `VERIFY_OTHER` | General verifier execution or serialization error |
| `-32011` | `VERIFIER_NOT_FOUND` | Unknown or disabled verifier ID |
| `-32012` | `TOOL_MISSING` | Required verifier binary is not installed (message includes exact install command) |
| `-32013` | `CAPABILITY_UNSUPPORTED` | Operation requires a capability this verifier does not advertise |
| `-32014` | `VERIFY_TIMEOUT` | Verifier exceeded its configured timeout and was terminated |
| `-32015` | `UNTRUSTED_WORKSPACE` | Custom verifier binary path blocked in an untrusted workspace |
| `-32602` | `INVALID_PARAMS` | Malformed command parameters |
| `-32800` | `REQUEST_CANCELLED` | Request cancelled via `$/cancelRequest` |

---

## Configuration `[VERIFY-CONFIG]`

Configuration follows `[CONFIG-RESOLUTION]`: `sharplsp.toml` `[verify]` table plus VS Code `sharplsp.verify.*` settings.

```toml
[verify]
# Active verifiers. Empty = auto-detect from workspace files (off when none exist).
verifiers = ["muro", "lean", "leantesting"]
# Re-verify open proof files automatically on save.
verify_on_save = true
# Default timeout per file verification in seconds.
timeout_secs = 30
# Default reduction/solver fuel budget (used by Muro `--fuel`, etc.).
default_fuel = 2000
# Emit F#/C# tests automatically during verification runs when configured.
generate_tests_on_verify = true

[verify.paths]
# Optional explicit tool paths (restricted in untrusted workspaces).
muro = ""
lean = ""
lake = ""
leantesting = ""
leancil = ""
coq_lsp = ""
dafny = ""
fstar = ""
```

- **Auto-activation rule:** Every verifier is **off by default** when a workspace contains no matching proof/manifest files and `[verify].verifiers` is unset. When matching files exist (`.muro`, `.lean`, `leantesting.json`, `verified.json`, `.v`, `.dfy`, `.fst`), the matching verifier activates automatically unless explicitly excluded.
- **Workspace Trust:** Every `sharplsp.verify.paths.*` setting is listed in `package.json` `capabilities.untrustedWorkspaces.restrictedConfigurations`.

---

## Verifier Adapters `[VERIFY-ADAPTERS]`

### Muro Adapter `[VERIFY-ADAPTERS-MURO]`

- **Discovery:** Configured path → `PATH` (`muro`) → `~/.local/share/mise/shims/muro` → `mix muro`. Reports version from `muro --version` and `mise use -g github:murolang/muro@0.28.24` when absent.
- **Checking:** Runs `muro check --json [--fuel N] <file.muro>` and parses schema `muro.check/v1`.
  - Maps `spec`, `run`, `evidence`, `session`, `conform`, `meet`, `choreography`, `family`, `temporal`, `axiom`, `data` declarations to `VerificationObligation` records.
  - Maps `proved` → `Proved` (only when zero axiom dependencies and zero holes), `failed` → `Failed`, `unknown` (including `out of fuel` → `OutOfFuel`, unsolved `?` hole → `Unknown`, axiom dependency → `Unknown`).
  - Maps protocol `parties` mismatches to LSP diagnostics with `relatedInformation` pointing to every participating party's source range.
- **Interactive Proof State & Holes:** Extracts hole obligations (`?`, expected type, local context) and declaration signatures/docs/equations at the cursor, supporting one-click **Fill Hole** via `muro fill <file.muro> --def <name> [--bound N] [--fuel N]`.
- **Protocol Visuals & Trace Stepper:** Generates interactive Mermaid/SVG graphs via `muro emit --backend mermaid` and `muro emit --backend family-json`, generates valid NDJSON traces via `muro trace --generate`, and steps traces via `muro trace --json`.
- **F# & C# Test Generation:** Runs `muro emit <file.muro> --backend fsharp-test` (for `.fsproj`, F# first!) and `--backend csharp-test` (for `.csproj`), records emitted `.fs`/`.cs` test files as `GeneratedArtifact` records, and indexes every `[<Fact(DisplayName = "<file>:<line> <def>")>]` / `[Xunit.Fact(DisplayName = ...)]` mapping so Test Explorer groups generated tests under their originating `.muro` definition and Go to Definition jumps back to `<file>:<line>`.
- **Lean 4 Double-Check:** Supports `muro emit <file.muro> --backend lean` followed by `lean <stem>.lean` to kernel-verify emitted equations in Lean 4.
- **Interactive Queries:** Supports `muro run <file.muro> <def> [args...]` and `muro mutate <file.muro>`.

### Lean 4 Adapter `[VERIFY-ADAPTERS-LEAN]`

- **Discovery:** Configured path → `PATH` (`lean`, `lake`) → `~/.elan/bin/lean`.
- **Checking:** Runs `lean --json` (or `lake build` when inside a Lake workspace with `lakefile.toml`/`lakefile.lean`). Parses structured JSON diagnostics, extracts all `theorem`/`lemma`/`def`/`inductive`/`structure` declarations, flags any `sorry`, `admit`, or custom `axiom` as `Unknown` (never `Proved`), and checks `warningAsError` cleanly.
- **Interactive Proof State:** Queries goal/tactic state at the cursor (connecting to `lean --server` via `$/lean/plainGoal` and `$/lean/plainTermGoal` when available, with deterministic declaration/diagnostic fallback), returning structured hypotheses, active goals, expected type, and `"Try this"` quick-fix suggestions.
- **Interactive Queries:** Evaluates `#check`, `#eval`, `#print axioms` against the file's imports in an isolated scratch check without mutating the user's file.

### LeanTesting Bridge Adapter `[VERIFY-ADAPTERS-LEANTESTING]`

- **Discovery:** Activates when `leantesting.json` or `laws-manifest.json` exists in the workspace; locates `leantesting` in configured path / `PATH` / `~/.dotnet/tools`.
- **Code ↔ Proof Coverage:** Parses `laws-manifest.json`, `method_inventory.json`, `method_coverage_baseline.json`, and `conformance_vectors.json` directly in Rust (zero shelling out required to render coverage & anchors!).
- **Obligations & Links:** Maps each law in `laws-manifest.json` to a `VerificationObligation` carrying BOTH its Lean theorem location AND its anchored F#/C# source file + line range (`CodeBridgeLink`), flagging unproved branched methods, drifted ranges, and axiom violations (`sorry` / non-standard axioms).
- **Test Explorer & Oracle:** Surfaces `[LeanVectors]` / `[VerifiesLaw]` conformance and differential oracle runs as linked artifacts, with one-click jump between the .NET method, its Lean theorem, and its xUnit/Expecto conformance test.

### LeanCIL & Sizzle Adapter `[VERIFY-ADAPTERS-LEANCIL]`

- **Discovery:** Activates when `leancil` / `sizzle` is present or `verified.json` artifacts exist.
- **Verification:** Reads `verified.json` reports and runs `leancil blockers` / `leancil verify` / `leancil new-proof` against compiled F# and C# Release `.dll` assemblies, mapping verified/refuted CIL methods back to source spans and offering one-click proof scaffolding.

### Rocq (Coq) Adapter `[VERIFY-ADAPTERS-ROCQ]`

- **Discovery:** Configured path → `PATH` (`coq-lsp`, `vsrocqtop`, `rocq`, `coqc`).
- **Interactive Frontier Stepping:** Advertises `frontier_stepping = true`, `proof_goals = true`, and `interactive_queries = true`. Maintains per-document checked frontier line; edits at line `L` immediately retract the frontier to `<= L - 1` (proved in [VERIFY-PROOFS]). Exposes `Step Forward`, `Step Back`, `Verify to Cursor`, `Verify All`, and `Reset`, plus Goals / Shelf / Admitted panes and `Search`/`Check`/`About`/`Print` queries.

### Dafny Adapter `[VERIFY-ADAPTERS-DAFNY]`

- **Discovery:** Configured path → `PATH` (`dafny`) → `~/.dotnet/tools/dafny`.
- **Counterexamples & C# Translation:** Advertises `continuous_check = true`, `counterexamples = true`, and `code_generation = true`. Runs `dafny verify` / `dafny server` and parses verification diagnostics + counterexample variable/state traces into `CounterexampleTrace`, plus supports `dafny translate cs` artifact emission.

### F\* Adapter `[VERIFY-ADAPTERS-FSTAR]`

- **Discovery:** Configured path → `PATH` (`fstar.exe`, `fstar`).
- **Chunked Interactive Protocol:** Advertises `frontier_stepping = true` and `proof_goals = true`. Drives `fstar.exe --ide` JSON chunk push/pop/cancel protocol, rendering checked frontier decorations and SMT/tactic proof goals tailored for F# teams.

### CsVerify / Inline .NET Contracts Adapter `[VERIFY-ADAPTERS-CSVERIFY]`

- **Discovery:** Activates when contract verification packages or `[Requires]`/`[Ensures]` verification annotations are detected in `.fs`/`.cs` projects.
- **Inline Verification:** Reports contract obligations and counterexample assignments directly on F# and C# methods without requiring a separate proof file.

---

## Interactive Editor & Workbench UI `[VERIFY-UI]`

Every UI surface is a 100% reactive projection of Signals on `App` ([VSCODE-REACTIVITY-STATE]).

### Interactive Proof Workbench Webview `[VERIFY-UI-WORKBENCH]`

Opened beside the active editor (`sharplsp.verify.openWorkbench`, singleton panel with single message listener, nonce-gated CSP, zero `innerHTML` sinks for untrusted text, semantic landmarks `<header>`, `<nav>`, `<main>`, `<search>`, ARIA `tablist`/`tabpanel` with `focusgroup` & keyboard arrows, VS Code theme CSS variables + `color-scheme: light dark`, and high-contrast status indicators using icon + label + color — never color alone).

The Workbench presents **five capability-gated tabs** plus a persistent top action bar:

- **Top Action Bar:** Active verifier badge(s), summary pill (`✓ Proved`, `✗ Failed`, `? Unknown/Holes`, `⏱ Out of Fuel`), **Verify File**, **Verify Workspace**, **Add Verification…**, **Open Split (Code ↔ Proof)**, and **Pin / Pause** toggles.
- **Tab 1 — Live Proof State (Infoview):**
  - Tracks the active editor's cursor in real time (or stays locked on a pinned location with a **Reveal Pin** jump button).
  - Displays **Frontier Toolbar** (`Step Back`, `Step Forward`, `Verify to Cursor`, `Verify All`, `Reset`) whenever the active verifier advertises `frontier_stepping`.
  - Renders **Active Goals** (index, goal name, expected type, structured local hypotheses with optional **Goal Diff** highlighting additions/removals from the prior cursor position, and Shelf / Admitted count).
  - Renders **Hole Actions** (`Fill Hole`, `Increase Fuel`, `Copy Goal`) directly inline on `?`/`sorry`/`admit` obligations, applying edits cleanly via `vscode.workspace.applyEdit`.
  - Renders **Related Locations** (e.g., both protocol parties, axiom origins, anchored F#/C# method) as one-click navigation buttons.
- **Tab 2 — Obligations & Coverage:**
  - Multi-facet filter bar (`<search>` query, Verifier filter chips, Status filter chips, Language filter: All / F# / C# / Proof).
  - **Axiom & Soundness Audit Strip:** Explicitly flags any `sorry`, `admit`, `?`, `out of fuel`, or custom `axiom` dependency so no user ever mistakes an incomplete proof for a kernel-checked one.
  - **Code ↔ Proof Coverage Summary** (shown when any active verifier advertises `code_bridge`): per-project coverage bar, proved/total branched methods, drifted anchor warnings, and one-click **Open Side-by-Side** or **Scaffold Proof**.
  - Interactive sortable/clickable obligations list; clicking any row jumps directly to its source range and focuses its proof state.
- **Tab 3 — Counterexamples & Protocol Traces:**
  - **Counterexample Inspector** (when `counterexamples` capability is present): step-by-step execution trace table showing variable bindings, parameter values, and the violated assertion line with click-to-navigate.
  - **Protocol Diagram & Trace Stepper** (when `protocol_visuals` capability is present, e.g., Muro sessions/choreographies/families): displays protocol flowchart/sequence graph + interactive trace stepper (`Generate Traces`, `Step Next`, `Step Back`, `Reset`, live **Legal Next Transitions** list, and violation prefix highlighting).
- **Tab 4 — Interactive Query & Evaluator Console:**
  - Shown when the active verifier advertises `interactive_queries`.
  - Input bar with verifier-appropriate quick presets (e.g., `#check`, `#eval`, `#print axioms` for Lean; `Search`, `Check`, `About`, `Print` for Rocq; `run <def> <args>` and `mutate` for Muro), structured result output, timing, and click-to-rerun history.
- **Tab 5 — Artifacts & Generated Tests:**
  - Lists emitted F# tests, C# tests, Lean 4 kernel files, extracted CIL, and conformance vectors.
  - Actions: **Generate Tests**, **Open File**, **Run in Test Explorer**, **Go to Originating Equation**, and **Double-Check in Lean 4**.

### Proof Explorer Sidebar View `[VERIFY-UI-EXPLORER]`

Contributed under the existing `sharplsp-explorer` Activity Bar container as `sharplsp.verify.explorer` (**Proof Explorer**), alongside Solution Explorer and Processes:

- Hierarchical tree: **Verifier** → **File / Project** → **Declaration / Obligation** (with codicon + status description + duration/fuel).
- View title toolbar: **Verify Workspace**, **Open Proof Workbench**, **Add Formal Verification**, **Filter by Verifier**, **Filter Failed/Unknown Only**.
- Context menus on every item: **Verify**, **Inspect Proof State**, **Fill Hole** (when unknown/hole), **Generate F#/C# Tests** (when supported), **Go to Linked .NET Method / Proof**.
- Empty welcome view (`viewsWelcome`) offers one-click **Add Formal Verification to Project…** and **Detect Installed Verifiers**.

### Solution Explorer Badges & Proof Files `[VERIFY-UI-SOLUTION-EXPLORER]`

- Proof files (`.muro`, `.lean`, `.v`, `.dfy`, `.fst`, `.fsti`, `leantesting.json`) located under a `.fsproj` or `.csproj` directory appear under their project in Solution Explorer.
- A reactive `FileDecorationProvider` renders concise proof badges on proof files and bridged F#/C# source files: `✓` (Proved, green), `✗` (Failed, red), `?` (Unknown/Hole, amber), `⏱` (Out of Fuel, amber), `⟳` (Running, blue).

### In-Editor Decorations, CodeLens & Frontier `[VERIFY-UI-DECORATIONS]`

- **Gutter icons:** Per-declaration SVG shield/check/cross/question icons in `.muro`, `.lean`, `.v`, `.dfy`, `.fst`, and bridged `.fs`/`.cs` files.
- **Checked frontier tint:** Subtle left-border and translucent line decoration from line 1 through `frontier_line` for stepping provers, plus a distinct highlight on the active frontier boundary line.
- **CodeLens:** Status and action lenses directly above proof declarations and bridged F#/C# methods (`✓ Proved · Open Proof State`, `? Hole · Fill Hole`, `▶ Run Generated F#/C# Tests`, `↗ Open Linked Proof`).

### Guided "Add Formal Verification" Wizard `[VERIFY-UI-WIZARD]`

Invoked via `sharplsp.verify.add` (Command Palette, Solution Explorer right-click on any `.fsproj` or `.csproj`, or Proof Explorer welcome button):

1. **Pick Project:** Lists F# projects first (`.fsproj`), then C# projects (`.csproj`), or the workspace root.
2. **Pick Verifier(s):** Multi-select with live detection status (e.g. `✓ Lean 4 (4.x installed)`, `○ Muro (install: mise use -g github:murolang/muro@0.28.24)`, `○ LeanTesting`, `○ LeanCIL`, `○ Rocq / Coq`, `○ Dafny`, `○ F*`, `○ CsVerify`).
3. **Configure Integration:** Offers F# / C# test generation wiring, `sharplsp.toml` `[verify]` creation/update, and starter proof template.
4. **Scaffold & Open Split View:** Creates the starter proof file beside the project, updates `sharplsp.toml`, runs initial verification, and opens the **Implementation ↔ Proof + Proof Workbench** layout immediately.

### Test Explorer Linkage `[VERIFY-UI-TEST-EXPLORER]`

- Generated F# (`--backend fsharp-test`) and C# (`--backend csharp-test`) xUnit test files and LeanTesting `[LeanVectors]`/`[VerifiesLaw]` tests are automatically discovered by `SharpLspTestController`.
- Each generated test carries a link back to its originating `.muro` equation (`<file>:<line> <def>`) or Lean theorem (`laws-manifest.json`), surfaced as a **Go to Proof Definition** action and integrated in Test Explorer grouping & Proof Workbench Artifacts.

### Muro Language Support `[VERIFY-UI-MURO-LANG]`

- Registers the `muro` language ID (`.muro`), language configuration (comments `--`, brackets, Unicode operator helpers), and a lightweight TextMate grammar highlighting `def`, `data`, `spec`, `run`, `evidence`, `session`, `conform`, `meet`, `choreography`, `family`, `temporal`, `axiom`, `param`, `import`, `match`, `motive`, `rewrite`, `refl`, `leads_to`, `may fail`, `?` holes, and dependent type binders (`Π`, `λ`, `→`, `≡`).

### Status Bar Indicator `[VERIFY-UI-STATUS]`

- Displays live verification totals when any verifier is active in the workspace (hidden when no verification is configured or detected, respecting zero clutter). Clicking opens or focuses the Proof Workbench.

---

## Formal Verification of SharpLsp's Verification Engine `[VERIFY-PROOFS]`

SharpLsp formally verifies its own verification state machine in [src/proofs/VerificationState.lean](../../src/proofs/VerificationState.lean) (built by `lake build` in `make _proofs-lean`), proving four core theorems with `warningAsError true` and zero `sorry`/axioms:

1. **Soundness of aggregation (`aggregate_proved_iff_all_proved`):** A non-empty obligation set aggregates to `Proved` if and only if **every** obligation is `Proved`; any `Failed`, `Unknown`, `OutOfFuel`, `Running`, or `Stale` obligation strictly prevents `Proved`.
2. **Failure dominance (`aggregate_failed_if_any_failed`):** Any single `Failed` obligation forces the aggregate status to `Failed`, regardless of other statuses.
3. **Monotonic generation guard (`applyResult_ignores_stale`):** A late verification result from generation `g_res < g_cur` leaves the document verification state completely unchanged.
4. **Edit frontier safety (`retractFrontier_below_edit`):** An edit at 0-based line `editLine` always retracts the checked frontier strictly before `editLine` (or to `None` when `editLine = 0`), ensuring no edited or downstream line can ever remain marked verified.

---

## Testing `[VERIFY-TESTING]`

- **Formal proofs (`make _proofs-lean`):** `VerificationState.lean` compiles cleanly under Lean 4 with zero warnings and zero `sorry`.
- **Model freshness (`src/build/vsix/model-generators.test.mjs`):** `verify-model.mjs --check` passes on every platform.
- **Rust integration & E2E tests (`src/sharplsp/src/verify/`):**
  - Soundness aggregation, generation monotonicity, frontier retraction, capability gating, `sharplsp.toml` `[verify]` parsing & live config validation.
  - Real **Lean 4** E2E verification against real `.lean` fixtures (valid proof → `Proved`, `sorry` hole → `Unknown`, broken proof → `Failed`, fix → re-verify → `Proved`, live `#check` query).
  - Real **Muro** `muro.check/v1` JSON protocol parsing, protocol party diagnostics, hole extraction, F#/C# xUnit generated-test source mapping (`DisplayName` → `.muro:line`), trace stepping JSON parsing, and full live `muro` CLI E2E when `muro` is installed.
  - Real **LeanTesting** `laws-manifest.json` + `method_inventory.json` coverage & drift calculation against F# and C# project fixtures.
  - Real **Rocq**, **Dafny**, **F\***, **LeanCIL**, and **CsVerify** capability advertisements, frontier stepping transitions, counterexample trace parsing, and clean `TOOL_MISSING` error reporting with install commands when binaries are absent.
  - Cancellation (`$/cancelRequest` → `-32800` and child process cleanup) and workspace-trust path restriction.
- **VS Code Extension E2E tests (`src/editors/vscode/src/test/suite/verify-*.test.ts`, registered in `test-chunks.json`):**
  - Command registration, localization completeness (`package.nls.json`, `ja`, `zh-cn`), settings, and zero-footprint idle behavior.
  - Reactive Proof Workbench webview contract: nonce CSP, hostile XSS payload escaping (`</script>`, `<img onerror>`), light/dark theme tokens, all 5 tabs rendering from live Signals, Pin/Pause/Diff state, Frontier stepping controls, Filter chips, Counterexample & Protocol Trace stepper, Query console, and Artifacts actions.
  - Real end-to-end verification journeys on real F# (`.fsproj`) and C# (`.csproj`) + `.lean` / `.muro` fixtures: **Add Formal Verification wizard** → scaffold → verify → break proof → observe `Failed` in Workbench, Proof Explorer, Diagnostics & Gutter → fix → re-verify → `Proved` → open generated F#/C# test and jump back to proof!
