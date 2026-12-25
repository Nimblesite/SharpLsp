# Formal Verification in SharpLsp `[VERIFY]`

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, must have its assertions, input permutations and tied proofs before it goes in. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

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
2. **.NET code bridges (SharpLsp-owned):** **LeanTesting** links F# and C# methods to the Lean theorems about them, and **Osprey** proves promises in models of that code. LeanCIL and Sizzle follow after Coq ([VERIFY-DEFERRED]).
3. **Muro (`v0.28.23`):** `muro check --json` diagnostics with multi-party protocol `relatedInformation`, plus generated **F#** (`--backend fsharp-test`) and **C#** (`--backend csharp-test`) xUnit tests in Test Explorer with Go to Proof Definition back to `<file>:<line> <def>`, and `--backend lean` kernel cross-check.
4. **Standard LSP first:** Every editor receives diagnostics, CodeLens, and code actions over standard LSP; VS Code additionally mounts `@nimblesite/lsp-profiler-ui` (`verify` export) (Proof Explorer, reactive badges, gutter icons, status bar) plus SharpLsp's Solution Explorer proof folders, Test Explorer linkage, and guided setup wizard.

---

## Ecosystem Investigation & Taxonomy `[VERIFY-ECOSYSTEM]`

Formal verification tools for .NET fall into distinct roles. Every v1 tool claim below is pinned and cited to its primary documentation.

### Verifiers & .NET Bridges

| Verifier / Tool | Role | Ownership | Source & Manifests | Verified CLI / Artifacts | F# & C# Support |
|---|---|---|---|---|---|
| **Lean 4** (`lean`, `lake`) | Standalone dependently typed theorem prover (batch check + soundness audit) | `lspkit` (`lspkit_server::verify`) | `.lean`, `lakefile.toml` / `lakefile.lean` | `lean --json`, `lake build`, `sorry`/`admit`/custom `axiom` soundness audit | Proves standalone models & state machines (e.g. SharpLsp's `src/proofs/*.lean`); pairs with **LeanTesting** and **LeanCIL** to bind proofs to .NET code. Model-only proofs are explicitly labeled as not linked to .NET code. |
| **LeanCIL** (later; [NethermindEth/LeanCIL](https://github.com/NethermindEth/LeanCIL)) | Compiled-CIL binary verifier (Lean 4 over `.dll` IL bytecode) | SharpLsp (.NET bridge) | Compiled `.dll` + `.lean` proofs + `verified.json` | Reads `verified.json` and runs `leancil` verification over compiled Release assemblies (proofs, no SMT counterexamples) | **F# and C#** (operates on compiled .NET CIL bytecode, so F# and C# methods are verified identically). |
| **LeanTesting** ([wieslawsoltes/LeanTesting](https://github.com/wieslawsoltes/LeanTesting)) | **Code-Bridge & Differential Conformance Provider** (not a separate proof language) | SharpLsp (.NET bridge) | `leantesting.json`, `laws-manifest.json`, `method_inventory.json`, `conformance_vectors.json`, `[LeanLaw]` / `[LeanVectors]` / `[VerifiesLaw]` | Reads manifests directly in Rust; surfaces method proof coverage, `LT0001`–`LT0004` drift diagnostics, and xUnit conformance/oracle tests | **C#**: links methods to Lean 4 theorems and tracks proof coverage over every method. Its inventory reads `*.cs` only, so it reports nothing for F# source. Linked conformance tests open in Test Explorer. |
| **Muro** (`v0.28.23`, [release](https://github.com/murolang/muro/releases/tag/v0.28.23), [Hex](https://hex.pm/packages/muro)) | Standalone spec/run/evidence + protocol language | `lspkit` (`lspkit_server::verify`) | `.muro`, `muro.toml` | `muro check --json [--fuel N]` (`muro.check/v1`, [check-json.md](https://github.com/murolang/muro/blob/v0.28.23/manual/check-json.md)), `muro emit --backend fsharp-test` ([fsharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/fsharp-test.md)), `--backend csharp-test` ([csharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/csharp-test.md)), `--backend lean` ([lean.md](https://github.com/murolang/muro/blob/v0.28.23/manual/lean.md)) | **F# and C#** (emits xUnit tests for both, with `DisplayName = "<file>:<line> <def>"`, plus Lean 4 kernel files). Model proofs are labeled *model only, not linked to .NET code* unless linked by a bridge. |
| **Osprey** (`0.51.2`, [docs](https://www.ospreylang.dev/docs/proofs/formal-verification/)) | Language with compile-time promises (`@bound`, `@requires`, `@ensures`) and kernel-checked theorems | SharpLsp | `.osp`, `.ospml`, `osprey.toml` | `osprey --check`, `--ast-json`, `--source-graph` ([VERIFY-ADAPTERS-OSPREY]) | Models of F# and C# code; not yet linked to .NET methods ([osprey#841](https://github.com/Nimblesite/osprey/issues/841)). |
| **Sizzle** (later; [simon-ai-labs/sizzle](https://github.com/simon-ai-labs/sizzle), pilot `0.1.0-pilot.1`) | Inline C# contract attributes proved against compiled `net11.0` Release `.dll` via LeanCIL | SharpLsp (.NET bridge) | `.cs` (`[Verify]`, `Spec.Requires`, `Spec.Ensures`, `[Transition]` via `Sizzle.Contracts` / `Sizzle.Sdk`), `proofs/*.lean` | `dotnet build -c Release -p:SizzleVerifyOnBuild=true`, `sizzle verify / check / catalog / emit-lean / doctor / inspect`; build diagnostics `SIZ2001`/`SIZ2002` (refuted with concrete DLL counterexample), `SIZ3001` (unproved/drifted), `SIZ40xx` | **C#-only** (`net11.0` Release). Displays concrete counterexample witnesses only when Sizzle supplies `SIZ2001`/`SIZ2002`. |

### How LeanTesting Differs `[VERIFY-ECOSYSTEM-LEANTESTING]`

`wieslawsoltes/LeanTesting` is **not** a competing proof language and **not** a duplicate of Muro. It is a **Code-Bridge & Differential Conformance Provider** over Lean 4:

1. **Muro** writes self-contained `.muro` specifications, executable `run` definitions, explicit proofs, and session/choreography protocols, and emits F#/C# xUnit tests (`--backend fsharp-test` / `--backend csharp-test`) or Lean 4 files. Model proofs in `.muro` or standalone `.lean` files carry **no link** to compiled .NET code and MUST be labeled *"model only, not linked to .NET code"*; passing generated tests NEVER increase formal proof counts.
2. **LeanTesting** keeps hand-written .NET implementations and a **Lean 4** proof suite synchronized via `laws-manifest.json`, `[LeanLaw]` anchor diagnostics (`LT0001`–`LT0004`), method-level coverage baselines (`method_inventory.json`), and xUnit vector/oracle differential tests (`[LeanVectors]`, `[VerifiesLaw]`).

In SharpLsp, every code bridge plugs in behind `lspkit_server::verify`'s `VerifierBackend` trait by advertising `code_bridge = true`, which lights up the same coverage summary, drift diagnostics and CodeLens jumps between F#/C# methods and their proofs.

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

A check that runs code the workspace supplies is refused the same way, on save and on command, through the one gate `VerifyContext::require_trust`: a Lean file (elaboration runs its `#eval`s), a LeanTesting project (its build), and an Osprey project (its own checkers). A lone Osprey program or a Muro book runs no workspace code and is checked in any workspace.

### Upstream `lspkit` Boundary `[VERIFY-INVARIANTS-LSPKIT]`

`lspkit` owns the verifier-neutral core (`crates/lspkit-server/src/verify` + `packages/lsp-profiler-ui/src/verify` + `docs/models/verify.td` + `proofs/VerificationState.lean`), published to crates.io and npm FIRST. SharpLsp depends on published `lspkit_server::verify` and `@nimblesite/lsp-profiler-ui` (`verify` export) only — never path dependencies, submodules, or duplicated core models. Neither ships as its own package: lspkit adds no new crates or npm names ([SHARPLSP-ARCHITECTURE-NO-NEW-PACKAGES]) and no feature flags ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS]). SharpLsp keeps exclusively its own backends (LeanTesting, Osprey), Solution Explorer, Test Explorer, F#/C# CodeLens, Add Formal Verification wizard, and `.muro` language support.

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
            LT["LeanTesting (F# + C#)"]
            OSP["Osprey (F# + C#)"]
        end
    end

    VUI & SE & TE & WIZ -- "workspace/executeCommand<br/>sharplsp.lspVerify.*" --> VH
    VH -- "publishDiagnostics · codeLens · codeAction<br/>sharplsp/verify/stateChanged" --> VUI & SE & TE
    VH --> SVC
    SVC --> MURO & LEAN & LT & OSP
```

### LSP Mapping `[VERIFY-ARCHITECTURE-LSP]`

| Need | Standard LSP Mechanism |
|---|---|
| Discover verification | `executeCommandProvider.commands` lists every `sharplsp.lspVerify.*` command; live verifiers, availability and versions come from `sharplsp.lspVerify.capabilities` (`VerifyCapabilities`). Availability depends on `[verify]` tool paths and Workspace Trust, which load after `initialize`, so `initialize` advertises no verifier list and probes no tool |
| Every verification operation | `workspace/executeCommand` with `sharplsp.lspVerify.<action>` and one JSON params object |
| Proof failures, holes, axiom deps, drift, protocol mismatches | `textDocument/publishDiagnostics` for proof files whenever they change, `source` = verifier ID, kept when the file closes and cleared when it is deleted or proved (with `relatedInformation` for protocol parties & linked .NET methods); C# and F# files keep the compilers' diagnostics, lenses and actions |
| Live per-declaration status & jumps | `textDocument/codeLens` (`✓ Proved`, `✗ Failed`, `? Unknown`, `⏱ Out of Fuel`, and on a linked method a jump to its proof) |
| Quick follow-up actions | `textDocument/codeAction` (`Verify File`, `Generate F#/C# Tests` where the system can) |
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
| `sharplsp.lspVerify.verifyFile` | `VerifyFileParams` | `VerificationFileReport` | Verify one proof file |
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
# Install a system's pinned checker when it is needed and missing ([VERIFY-INSTALL]).
# false in any configuration layer turns installing off.
install_tools = true
# Also generate tests on each run, in every system that can.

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

## Installing Checkers `[VERIFY-INSTALL]`

Choosing a system, or checking a file whose checker is missing, installs the checker and then checks. No terminal, no web page, no other package manager. The host has **one** installer for every system (`src/sharplsp/src/verifiers/install`): it sits in front of every backend, so the wizard, Verify File, Verify All, a check on save, Generate Tests and the Proof Explorer all get a tool the same way. A system is described by data alone; adding one adds an entry to the lock file, never code or UI ([VERIFY-GENERIC-NO-IDS]).

### One pinned source `[VERIFY-INSTALL-PINS]`

`src/build/verifiers/verifiers.lock.json` is the only place that names a version, a URL or a SHA-256, for CI and for the editor. It is compiled into the host, so nothing in a workspace can change it. Per system it also gives the display `name`, the `kind` of download (`file`, `tar.gz`, `zip`, `dotnet-tool`), the `executable` inside it, and the systems it `requires`: LeanTesting requires Lean 4, so choosing it installs both.

The bytes are hashed as they arrive. A file whose SHA-256 differs is deleted, and nothing in it is unpacked or run. A .NET tool is installed by the .NET SDK from a folder that holds only the verified package: no other feed, and no `NuGet.config` of the user or the repository, is read.

### Who decides `[VERIFY-INSTALL-RULES]`

For each tool a check needs, the first rule that applies decides:

| Rule | What happens |
|---|---|
| `[verify.paths]` names it, or it is on `PATH` or in its own installer's folder | The user's own tool runs. A configured path that does not exist is reported, never replaced |
| SharpLsp installed the pinned version before | That one runs |
| The pinned version has no build for this computer | Says so |
| `[verify] install_tools` is `false` | Says so |
| The workspace is not trusted | Says so (`-32015`) |
| Otherwise | It is installed |

- **Off means off.** `install_tools = false` in any layer, the user's own file, the repository's `sharplsp.toml` or the editor's settings, is not overruled by another. VS Code's `sharplsp.verify.installTools` is a machine setting, so a repository's `.vscode/settings.json` cannot set it.
- **Untrusted workspaces never install.** A tool that SharpLsp installed earlier may still check a file there when that runs no workspace code ([VERIFY-INVARIANTS-SAFETY]), exactly as a tool on `PATH` may. It never writes generated tests there.
- **Known before choosing.** Each entry of `sharplsp.lspVerify.capabilities` whose tool is missing carries `install`: `automatic`, `manual` or `unsupported`. `install_hint` says it in words; for `unsupported` it is the reason, such as "Muro 0.28.23 has no build for Windows x64".

### Where it goes `[VERIFY-INSTALL-FOLDER]`

| Platform | Folder |
|---|---|
| Linux | `$XDG_DATA_HOME/sharplsp/tools`, by default `~/.local/share/sharplsp/tools` |
| macOS | `~/Library/Application Support/SharpLsp/tools` |
| Windows | `%LOCALAPPDATA%\SharpLsp\tools` |

No administrator rights are needed, and `PATH`, shell profiles and other package managers' folders are never changed. Each version has a folder of its own, `<system>/<version>-<hash>`; a new version removes the one it replaces.

### All or nothing `[VERIFY-INSTALL-WHOLE]`

Work happens in an `.unfinished` folder beside the finished versions, and a version appears by one rename. One process at a time holds a tool's folder: a second window waits, then finds the tool there. Whatever stops an installation, an error, the user or a crash, the tool in place is the one from before or the whole pinned one, and the next try starts clean.

### Progress and cancelling `[VERIFY-INSTALL-PROGRESS]`

The host shows an LSP progress "Installing *name version*" with megabytes and percentage, and cancelling it stops the installation. Checks that need the same tool share one installation. It belongs to none of them: an edit, a newer save or a cancelled check does not throw a download away. An editor that shows no progress gets its check all the same.

### When it fails `[VERIFY-INSTALL-FAILURES]`

Every failure reads "*Name* could not be installed: *reason*. Verify again to retry." The reasons are told apart: no connection, a proxy that does not answer, an HTTP status, a download that stopped, a wrong hash, a full disk, a folder that cannot be written, a damaged download, no .NET SDK, and cancelled. A cut download goes on where it stopped, up to four times without progress, before it counts as failed. Downloads use the machine's certificates and the `HTTPS_PROXY` and `NO_PROXY` environment.

The answer to Verify File carries the message. Verify All and saves have no answer of their own to carry it, so it is shown once. After a failure the host does not try again on its own, not for each file of Verify All and not on every save: the next time the user asks for a check, it does.

### Tested from nothing `[VERIFY-INSTALL-TESTING]`

- `tests/e2e_modules/verify_install.rs` starts, for each system, on a computer without any checker and ends at `Proved` with the real pinned downloads; a platform without a build must say so instead.
- `verify_host_tests/installing.rs` drives every failure, cancelling, retrying, sharing, trust, the setting and the user's own tool through the host with a download server that misbehaves on request.

---

## Verifier Adapters `[VERIFY-ADAPTERS]`

Every backend sits behind the same `VerifierBackend` trait and all are equal ([VERIFY-GENERIC]). Lean 4 and Muro ship in `lspkit_server::verify`; SharpLsp registers **LeanTesting** and **Osprey**, and later systems the same way. Each one's settings and docs land in the same pull request as its working, tested and verified backend ([SHARPLSP-ARCHITECTURE-NO-HALF-BAKED]).

### Lean 4 Batch Adapter (via `lspkit_server::verify`) `[VERIFY-ADAPTERS-LEAN]`

Provided by `lspkit-server`'s `verify` module ([LSP-VERIFY-ADAPTER-LEAN]): runs `lean --json` / `lake build` and enforces a strict soundness audit rejecting `sorry`, `admit`, and custom `axiom` declarations (`Verdict::Unknown { reason: Hole | AxiomDependency }`, never `Proved`). No home-grown infoview in v1.

### LeanTesting Bridge Adapter (SharpLsp-owned) `[VERIFY-ADAPTERS-LEANTESTING]`

- **Discovery:** Activates when `leantesting.json` or `laws-manifest.json` exists in the workspace; locates `leantesting` in configured path / `PATH` / `~/.dotnet/tools`.
- **Tool:** three read-only `leantesting` commands (law verification, method inventory, coverage) and `laws-manifest.json`. Nothing in the project is regenerated or written.
- **Obligations & Links:** each law is one `VerificationObligation` with its `CodeBridgeLink` (source method + Lean theorem). A theorem's short name that several namespaces declare gets no line rather than a wrong one. Methods without a law count in the coverage figure (`coverage.unproved_symbols`), not as rows.
- **Lean re-checks every law:** `laws-manifest.json` is only a record. The backend builds each law's module with the project's own `lake` and asks Lean for the theorem's axioms on every run, so `Proved` never rests on the file. This runs the project's Lake configuration, so it needs a trusted workspace.
- **Verdicts:** a broken source contract → `Failed`; source changed since the inventory, or no inventory at all → `Unknown { reason: MissingEvidence }` and a drifted link. Output the backend cannot read is an error, never a pass.
- **Languages:** C# laws are anchored by attribute; F# laws are declared as contracts in the settings file. The tool's method inventory reads `*.cs` only, so the coverage figure is **C#-only** and F# never gets one.

### Muro Adapter (via `lspkit_server::verify`, pinned `v0.28.23`) `[VERIFY-ADAPTERS-MURO]`

Provided by `lspkit-server`'s `verify` module ([LSP-VERIFY-ADAPTER-MURO]), verified against **Muro `v0.28.23`** ([GitHub release](https://github.com/murolang/muro/releases/tag/v0.28.23), [Hex](https://hex.pm/packages/muro)):

- Runs `muro check --json [--fuel N] <file.muro>` with `MURO_NO_UPDATE_CHECK=1`, parsing schema `muro.check/v1` ([manual/check-json.md](https://github.com/murolang/muro/blob/v0.28.23/manual/check-json.md)).
- Maps `meet` divergence and `choreography` branch `parties` (`{name, side, range}`) to LSP diagnostic `relatedInformation`.
- Runs `muro emit <file.muro> --backend fsharp-test [--impl Module]` ([manual/fsharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/fsharp-test.md)) for F# projects and `--backend csharp-test [--impl Type]` ([manual/csharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/csharp-test.md)) for C# projects, indexing `DisplayName = "<file>:<line> <def>"` for Test Explorer Go to Proof Definition.
- Supports `muro emit <file.muro> --backend lean` ([manual/lean.md](https://github.com/murolang/muro/blob/v0.28.23/manual/lean.md)) for Lean 4 kernel double-checking.

### Osprey Adapter (SharpLsp-owned) `[VERIFY-ADAPTERS-OSPREY]`

Osprey ([ospreylang.dev](https://www.ospreylang.dev/docs/proofs/formal-verification/)) states promises above ordinary functions and refuses to compile code that could break them. Verified against `osprey 0.51.2`.

- **Discovery:** `.osp` and `.ospml` files. The project is the nearest `osprey.toml` at or above the file.
- **Obligations:** each `@bound`, `@requires` and `@ensures` promise (`types=bounded`) and each `theorem` (`types=dependent`, checked by Osprey's proof kernel).
- **Verification:** a file in a project is checked as `osprey <project> --check`, a lone file as `osprey <file> --check`. Promises are read from the compiler's own `--ast-json` and `--source-graph`, never by matching text.
- **Which checker reads a promise:** the first line that starts with exactly `// osprey: types=`, `//osprey: types=`, `# osprey: types=` or `#osprey: types=` names it; otherwise `[project].types`; otherwise none. Osprey 0.51.2 also reads other spacings and a leading byte-order mark, which earlier versions ignore. When the two readings name different checkers, SharpLsp names none, so no promise is `Proved` by a checker that did not run (`VerifierVerdicts.agreed_is_what_ran`).
- **Verdicts:** `bounded/out-of-range` and `dependent/kernel` → `Failed`, at the reported position. `bounded/unknown` → `Unknown { reason: MissingEvidence }`. A promise is `Proved` only when the check passes **and** its checker reads it.
- **Never silent:** some Osprey versions answer `ok` for a promise nothing checks ([osprey#781](https://github.com/Nimblesite/osprey/issues/781), [osprey#839](https://github.com/Nimblesite/osprey/issues/839)). Every version skips a contract in a `///` or `(* *)` comment, and a misspelt one such as `@bounds` or `@require` ([osprey#849](https://github.com/Nimblesite/osprey/issues/849)). The check can miss a `resume` that breaks an `@ensures` on a control operation ([osprey#851](https://github.com/Nimblesite/osprey/issues/851)), so such a promise can fail but is never proved. A refusal without a line is about the whole source. SharpLsp shows such a promise as `Unknown { reason: Unsupported }` with a warning on its own line, whichever Osprey is installed.
- **Limits, stated in the UI:** proofs are about Osprey code, so they are listed under **Not linked to code** until Osprey can name a .NET method ([osprey#841](https://github.com/Nimblesite/osprey/issues/841)), and no tests are generated yet ([osprey#840](https://github.com/Nimblesite/osprey/issues/840)). The checkers need a checkout until they can be installed ([osprey#837](https://github.com/Nimblesite/osprey/issues/837)). A JSON report ([osprey#838](https://github.com/Nimblesite/osprey/issues/838)) will replace reading the text diagnostics.

---

## VS Code & Editor UI `[VERIFY-UI]`

Every VS Code UI surface projects reactive Signals from `App` and `@nimblesite/lsp-profiler-ui`'s `verify` export's `VerifyStore` ([VSCODE-REACTIVITY-STATE]).

### Proof Explorer Sidebar View `[VERIFY-UI-EXPLORER]`

Mounted from `@nimblesite/lsp-profiler-ui` (`verify` export) under `sharplsp-explorer` (`sharplsp.verify.explorer`):

- **Starts from the user's code** ([VERIFY-GENERIC-CODE]): **Project** → **Method** → **Guarantee**, for C# and F# alike. Each guarantee shows its verdict and, in muted text, the system that checked it. Results from several systems for one method sit together under that method.
- A guarantee reads as what its author wrote above it, and as its name when nothing is written there. A definition that merely checks promises nothing, so it is not listed or counted.
- Proofs not linked to code are listed after the projects under **Not linked to code**, each with its project beside its system, so a model proof is never mistaken for a guarantee about the program.
- Verdict + freshness glyphs: `✓` only when `Verdict::Proved` AND `Freshness::Current`; `✗` for `Failed`; `⏱` for `Unknown(OutOfFuel | Timeout)` (still counted as Unknown); `?` for other `Unknown`; `⟳` for `Running`; dimmed stale state for `Stale`.
- Toolbar: **Verify All**, only while the workspace has proof files, and **Add a Guarantee…**. Nothing else.
- Empty view, one sentence and one button: **Add a Guarantee…** without proof files, **Verify All** when there are some that have not been checked.

### Solution Explorer Badges & Proof Files `[VERIFY-UI-SOLUTION-EXPLORER]`

- Proof files (every extension and project-file name the host's `VerifierInfo` lists, which are the files a system checks, never its settings or build files) beside a `.fsproj` or `.csproj` appear under a `Proofs` node inside their project in Solution Explorer.
- The node follows the disk even where the editor reports no file events (on Linux, a folder made inside a brand-new one; anywhere, `files.watcherExclude`): once a second, the folders of loaded projects and listed proofs are checked for entries that came or went.
- Reactive `FileDecorationProvider` from `@nimblesite/lsp-profiler-ui` (`verify` export) paints live proof badges on proof files and bridged F#/C# files (immediately retiring `✓` on edit when freshness becomes `Stale`).

### In-Editor Decorations & CodeLens `[VERIFY-UI-DECORATIONS]`

- **Gutter icons:** Per-declaration shield/check/cross/clock/question icons on proof files and bridged F#/C# methods, updated reactively from `VerifyStore`.
- **CodeLens:** Status and navigation lenses above proof declarations and bridged F#/C# methods (`✓ Proved`, `✗ Failed`, `⏱ Unknown (Out of Fuel)`, `? Unknown`, and on a linked method a jump to its proof). Model-only proofs clearly state *"model only"*.

### Add a Guarantee… `[VERIFY-UI-WIZARD]`

Invoked via `sharplsp.verify.add` (Command Palette, right-click in a C# or F# editor, Solution Explorer right-click on any `.fsproj`/`.csproj`, or Proof Explorer welcome view):

1. **What do you want to guarantee?** Invoked on a method, file or project, that answer is already known and this step is skipped. Otherwise the user picks one of their C# or F# projects.
2. **How?** One list of the systems that support that language, from the host's `VerifierInfo`: name, one plain sentence on what it is good for, and what picking it leads to: "Installed", "Installs automatically", "Not available" with the reason, or "Set up" where installing is off. Nothing is preselected ([VERIFY-GENERIC-NEUTRAL]). Picking a system that is not available says why and writes nothing.
3. **Done.** The host writes that system's starter; the editor opens it beside the code, in the column that already shows a proof if there is one, and verifies it at once. The proof with its verdict is the confirmation: success shows no message, and a check that could not run says why. A missing tool is installed by that check ([VERIFY-INSTALL]). Only where installing is off does the user get one **Set Up** action, which opens the system's own page, never a dead end.

The host owns the starter and any `sharplsp.toml` edit, so every editor offers the same wizard for every system and names none ([VERIFY-GENERIC-NO-IDS]):

`sharplsp/verify/add {workspaceRoot, projectPath, verifier}` → `{verifyFile, openFile, created}`

- `projectPath` is the chosen `.fsproj` or `.csproj`; `verifier` is one `VerifierInfo.id`. The editor then verifies `verifyFile` and opens `openFile` beside the code.
- The starter goes under the project's folder and is a real, checkable proof. A file that already exists is kept and opened, never overwritten; `created` lists only what this request wrote.
- **Adding a system never switches another off.** With no `verifiers` list, or an empty one, every system is automatic and `sharplsp.toml` is not touched. A list that names some systems gets the new one, once, in the configuration the host actually loads (the nearest `sharplsp.toml` at or above the workspace root). It is edited as a TOML document, so comments, spacing, dotted or inline `verify` keys and every other table survive, and the whole result is validated before writing.
- The new system runs before the host takes its next request, so checking the new proof straight away works.
- It is all or nothing: if any write fails, everything this request created is removed and the configuration is unchanged. An untrusted workspace is refused before anything is written ([VERIFY-INVARIANTS-SAFETY]).

### Generated Tests `[VERIFY-UI-GENERATE-TESTS]`

A project that built before tests were generated still builds afterwards.

- **C#:** an SDK project compiles every `.cs` file beneath its folder. Tests stay beside the proof when every project that compiles that folder references xUnit, itself or through an inherited `Directory.Build` or `Directory.Packages` file. Otherwise they go into the first xUnit project that references the proof's project.
- With no such project, or an explicit destination that would break a build, nothing is written and the message names the project and what it needs.
- **F#:** tests are written beside the proof, because a project compiles only the files it lists.
- The success message names the file that was written.

### Test Explorer Linkage `[VERIFY-UI-TEST-EXPLORER]`

- Generated F# (`--backend fsharp-test`) and C# (`--backend csharp-test`) xUnit test files and LeanTesting `[LeanVectors]`/`[VerifiesLaw]` tests are discovered by `SharpLspTestController`.
- Each generated Muro test parses `DisplayName = "<file>:<line> <def>"` to provide **Go to Proof Definition** directly back to the `.muro` equation line. Passing generated tests never increment formal proof counts.

### Proof Language Support `[VERIFY-UI-PROOF-LANG]`

Every supported proof language opens coloured, so no system looks better supported than another ([VERIFY-GENERIC-NEUTRAL]). Lean 4 (`lean4`) and Osprey (`osprey`, `osprey-ml`) use the language IDs and the unmodified grammars of their own VS Code extensions, so installing those changes no colour. Muro publishes no grammar, so SharpLsp has its own.

#### Muro `[VERIFY-UI-MURO-LANG]`

Registers the `muro` language ID (`.muro`), language configuration (`--` comments, brackets), and TextMate grammar for Muro keywords and dependent-type syntax (`def`, `data`, `spec`, `run`, `evidence`, `session`, `conform`, `meet`, `choreography`, `family`, `temporal`, `axiom`, `param`, `import`, `match`, `rewrite`, `refl`, `?`, `Π`, `λ`, `→`, `≡`).

### Status Bar Indicator `[VERIFY-UI-STATUS]`

The `verify` export of `@nimblesite/lsp-profiler-ui` shows only nonzero totals for Proved, Failed and Unknown, in that order (for example, **2 proved · 1 failed**). Only current proofs count as proved. Hide the indicator when no verifier is active or all three totals are zero.

---

## Deferred (Post-v1) `[VERIFY-DEFERRED]`

Additional systems are tracked separately (see [FORMAL-VERIFICATION-PLAN.md](../plans/FORMAL-VERIFICATION-PLAN.md)):

- **CsVerify** ([ashalkhakov/CsVerify](https://github.com/ashalkhakov/CsVerify)): ATS (*Applied Type System* / Xanadu)-inspired formal verification for plain **C#** (`CsVerify.Spec` with `Spec.Requires`/`Spec.Ensures`/`Spec.Invariant`/`Spec.Decreases`, linear views, Roslyn analyzers, Boogie + Z3 backend, optional `dotnet csverify erase`). C#-only; deferred until evaluated end-to-end.
- **Rocq / Coq** (`coq-lsp` / `vsrocqtop`), **Dafny** (`dafny verify` / `dafny translate cs`), and **F\*** (`fstar.exe --ide`): deferred: each arrives as one more backend behind the same generic UI ([VERIFY-GENERIC]).

After Coq, two more .NET bridges, each arriving with its working backend:

### LeanCIL Adapter (SharpLsp-owned, F# + C#) `[VERIFY-ADAPTERS-LEANCIL]`

- **Discovery:** Activates when `leancil` is configured/installed or `verified.json` artifacts exist beside compiled F# or C# projects.
- **Verification:** Reads `verified.json` reports and runs `leancil` verification against compiled Release `.dll` assemblies, mapping proved/failed CIL methods back to F# and C# source spans. Operates on CIL bytecode, so F# and C# are equally supported. LeanCIL produces proofs (no SMT counterexamples).

### Sizzle Adapter (SharpLsp-owned, C#-only) `[VERIFY-ADAPTERS-SIZZLE]`

- **Discovery:** Activates for C# (`net11.0`) projects referencing `Sizzle.Sdk` / `Sizzle.Contracts` (`[Verify]`, `Spec.Requires`, `Spec.Ensures`, `[Transition]`) or when `sizzle` is installed ([simon-ai-labs/sizzle](https://github.com/simon-ai-labs/sizzle), pilot `0.1.0-pilot.1`). **C#-only** — never offered or claimed for F# files.
- **Verification:** Runs `dotnet build -c Release`, reads `obj/sizzle/net11-release/result.json` (schema 3) and maps each result onto its C# method span:
  - `SIZ2001` / `SIZ2002` (refuted against compiled DLL) → `Verdict::Failed` with a verifier-supplied `CounterexampleWitness` showing concrete inputs, expected value, and actual DLL output.
  - `SIZ3001` / `SIZ3002` (proof open, or a resource limit reached) → `Verdict::Unknown { reason: MissingEvidence | OutOfFuel }`.
  - `SIZ1101` (method outside the CIL model) → `Verdict::Unknown { reason: Unsupported }`.
  - `SIZ40xx` (evidence missing, mismatched or altered) → `Verdict::Unknown { reason: ToolError }`.

---

## Formal Verification of the Verification Engine `[VERIFY-PROOFS]`

1. **Verifier-neutral state machine (`lspkit/proofs/VerificationState.lean`, `[LSP-VERIFY-PROOFS]`):** Formally proves soundness of `classifyObligation` (32 inputs), commutative/associative `aggregateVerdicts` and `aggregateFreshness`, `isEffectiveProved`, and that a late result counts exactly when its document was neither edited nor forgotten since the run began (`accepted_iff_not_superseded`). Emits `docs/models/verification-state-conformance.json` checked exhaustively by `crates/lspkit-server/src/verify`'s Rust CI test (failing CI on any drift between Lean and Rust).
2. **How the models here are checked:** `make _proofs-lean` builds every model in `src/proofs` with `lake build --wfail`, so a `sorry` (only a warning to plain `lean`) fails CI; then [src/proofs/AxiomAudit.lean](../../src/proofs/AxiomAudit.lean) fails CI when any declaration of any model rests on an axiom beyond `propext`, `Classical.choice` and `Quot.sound` (`sorryAx` included), or when a model file is not imported by the audit. A theorem here is about the Lean model, never about the Rust, C# or TypeScript: a model counts only while a test replays it on the shipped code, as items 3 to 6 do. The .NET code-bridge coverage model ([src/proofs/VerificationState.lean](../../src/proofs/VerificationState.lean)) emits a table that no test reads, so those coverage rules have no proof of the shipped code. The same holds for every other model in `src/proofs` that this section does not list.

3. **What each system may claim ([src/proofs/VerifierVerdicts.lean](../../src/proofs/VerifierVerdicts.lean)):** the verdict of a LeanTesting law (`lawVerdict`) and an Osprey promise (`promiseVerdict`), that an unchecked promise is never silent (`unchecked_is_never_silent`), that saves never run two checks of one file and lose none (`start_exclusive`, `start_loses_nothing`), that withdrawn trust stands (`withdrawn_trust_stands`), and that a push shows the latest result (`push_shows_latest`). It emits `docs/models/verifier-verdicts-conformance.json`, which the Rust tests replay on the shipped code.
4. **When a checker is installed ([src/proofs/ToolInstall.lean](../../src/proofs/ToolInstall.lean)):** something is installed exactly when the user has no tool, there is a build, the workspace is trusted and installing is on (`installs_iff`); the user's own tool always wins (`theirs_iff`); a layer that turns installing off stands (`off_stands`); "Installs automatically" and "Not available" are never wrong (`automatic_iff`, `unsupported_iff`); after any events in any order the tool in place is the old or the pinned one (`placed_is_pinned`), and trying again works (`retry_works`); a resumed download is the file (`resume_completes`); and a reason is told once (`told_once`). It emits `docs/models/tool-install-conformance.json`, which a Rust test replays on the shipped rules.
5. **Where generated C# tests go ([src/proofs/GeneratedTests.lean](../../src/proofs/GeneratedTests.lean)):** every project that compiles them has xUnit (`never_breaks_a_project`); they stay beside the proof when that is safe (`stays_where_it_is_safe`); a chosen destination is used or refused (`chosen_is_never_replaced`); and they are refused only when no project can hold them (`refused_only_without_a_home`). It emits `docs/models/generated-tests-conformance.json`, which a Rust test replays on real folders.
6. **The code both sidecars share ([SharpLsp.Sidecar.Common.lean](../../src/sidecars/SharpLsp.Sidecar.Common/proofs/SharpLsp.Sidecar.Common.lean)):** kept beside its project, where **Add a Guarantee…** puts a proof, and built and audited with the models above. It proves:
   - messages arrive complete and in order (`conversation_reads_back`), a cut-off frame is never delivered (`cut_frame_is_never_delivered`), an oversized one is refused (`oversized_length_is_refused`), and nothing is delivered that was not sent (`delivered_message_was_sent`);
   - a Razor path has one spelling (`razor_path_is_stable`), a module path is never rooted (`app_relative_is_never_rooted`), a safe file name holds no unsafe character (`safe_name_is_safe`), and Windows' extended-length prefix is only another spelling (`verbatim_path_is_an_alias`).

   It emits `docs/models/sidecar-common-conformance.json`, which `ProofConformanceTests.cs` replays on the shipped code.

### No fake proofs `[PROOF-GUARD]`

A proof about a copy of the code says nothing about the code. CI fails on one, on a document that leans on one, and on a test that cannot fail:

| Check | Fails the build on | Runs in |
|---|---|---|
| `src/build/ci/proof-guard.sh` | a proof file (Lean, Muro, SMT and others, or a Rust file with a Kani harness) that has no line in `proof-guard/manifest.txt`, or whose line does not hold; a condemned model past its date; a sentence in a document that claims a proof and names no tied proof file, or names a condemned one. A file counts as named by its path, or by an end of its path that no other file shares | `make _check-proof-guard`, part of `_lint-vsix`; the `proof-claims` job when only documents changed |
| `src/build/ci/proof-guard/Audit.lean` | a theorem that rests on `sorry`, on an axiom beyond Lean's three or on an unchecked kernel step, that would hold for any code, that is about nothing in the table the model prints, or that speaks of a function the table never runs | `make _proofs-lean` |
| `cargo kani list` | a harness file the manifest leaves out, or a listed one without a harness | `make _proofs-kani` |
| ESLint rule `no-hollow-assertion` | an assertion in the extension's tests that looks at nothing the code under test computed. It reads the syntax tree | `npm run lint:eslint` |

Each manifest line says how a file is tied. `replays` means that the model prints a table and a test replays it on the shipped code. `kani` means that the harness calls the shipped function itself. `condemned` means that nothing ties the model to the code, so no document may cite it as a proof, and the build fails once its date has passed: by then it is tied or deleted. `proof-guard/allow.txt` explains the sentences that use such words and claim nothing. One phrase explains its own words, on one line.

`proof-guard.test.sh`, `proof-guard/audit.test.sh`, `proof-guard/kani.test.sh` and `no-hollow-assertion.test.mjs` plant each fake and require the check to refuse it.

A green guard does not make a sentence true. Three things still need a reader: a sentence that names a tied proof file is taken at its word; in a document the list counts by lines, such as this one, an edit to a counted line goes unnoticed; and hollow tests in C#, F# and Rust are left to review, except that clippy refuses `assert!(true)`.

---

## Testing `[VERIFY-TESTING]`

- **Lean 4 proofs & conformance:** `make _proofs-lean` builds the models in `src/proofs` with zero warnings and diffs each table they emit against `docs/models`; `lspkit` CI verifies `crates/lspkit-server/src/verify` against the Lean-emitted 32-row + 220-multiset conformance table.
- **SharpLsp Rust .NET bridge & host tests:**
  - Real **LeanTesting** projects: a kept, a broken and a drifted law on F# and C#.
  - The [VERIFY-GENERIC-TESTING] suite, parameterised over every system × F# and C#, plus a check that editor code names no verifier ([VERIFY-GENERIC-NO-IDS]).
  - Real **Lean 4** and **Muro** end-to-end host routing, `[verify]` config validation, cancellation (`-32800`), and untrusted-workspace path rejection (`-32015`).
- **VS Code E2E tests (registered in `test-chunks.json`):**
  - Command registration, EN/JA/ZH localization completeness, Workspace Trust `restrictedConfigurations`, `.muro` language registration, and zero-footprint idle behavior.
  - Real F# (`.fsproj`) and C# (`.csproj`) solution E2E, run once per system: Add Formal Verification wizard → scaffold → verify → break → observe `Failed` in Proof Explorer, Solution Explorer badges, Diagnostics & CodeLens → edit → observe immediate `Stale` retirement → fix → re-verify → `Proved` → jump between code and proof. Systems that generate tests also run them in Test Explorer and jump back to the proof.
