# [SHARPLSP-SPEC] SHARPLSP

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, must have its assertions, input permutations and tied proofs before it goes in. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

**TECHNICAL SPECIFICATION v0.1**

## [SHARPLSP-MISSION] Mission

SharpLsp is an open-source, editor-agnostic [LSP 3.17](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/) implementation for C# and F#, with a Rust host and compiler-backed .NET sidecars.

### [SHARPLSP-MISSION-PRINCIPLES] Design Principles

- **Editor-agnostic:** use LSP 3.17+ without editor-specific APIs.
- **Language parity:** C# and F# share infrastructure, feature targets, and test standards.
- **Open dependencies:** use Roslyn and FCS without proprietary Visual Studio or C# Dev Kit components.
- **Rust hot path:** keep protocol handling, document state, syntax parsing, routing, and memoization in Rust.
- **Compiler semantics:** delegate semantic analysis to Roslyn and FCS; do not reimplement type checkers.

## [SHARPLSP-ARCHITECTURE] Architecture

### [SHARPLSP-ARCHITECTURE-TIERS] High-Level Architecture

SharpLsp uses a Rust host for the LSP protocol and syntax analysis, plus managed .NET sidecars for C#/[Roslyn](https://github.com/dotnet/roslyn) and F#/[FCS](https://fsharp.github.io/fsharp-compiler-docs/) semantic analysis.

Primary implementations: [main.rs](../../src/sharplsp/src/main.rs) (start-up and main loop), [dispatch.rs](../../src/sharplsp/src/dispatch.rs) (request routing), [handlers.rs](../../src/sharplsp/src/handlers.rs), [semantic.rs](../../src/sharplsp/src/semantic.rs), and the [sidecar protocol](../../src/sharplsp/src/sidecar/protocol.rs).

**Tier 1 — Rust LSP Host**

- Owns the LSP connection ([JSON-RPC](https://www.jsonrpc.org/specification) over stdio); answers `shutdown` the moment it arrives, ahead of any request in flight, so an editor's stop timeout never strands a restart
- Terminates cleanly when client stdin reaches EOF, with or without a preceding `shutdown`; internal input observers cannot keep the session alive
- Maintains the authoritative Virtual File System (VFS) with document state
- Runs [tree-sitter](https://tree-sitter.github.io/tree-sitter/) incremental parsing for both C# and F# (sub-millisecond re-parses)
- Hosts the [salsa](https://salsa-rs.github.io/salsa/) incremental computation database for caching and dependency tracking
- Routes requests: syntax-only requests are handled locally; semantic requests are dispatched to sidecars
- Manages sidecar lifecycle: spawn, health monitoring, crash recovery, graceful shutdown
- Coalesces rapid-fire requests, cancels stale in-flight requests, prioritizes interactive features

**Tier 2 — C# Sidecar (Roslyn)**

- Long-running .NET process hosting [Microsoft.CodeAnalysis](https://www.nuget.org/packages/Microsoft.CodeAnalysis) v5.3.0+
- [MSBuildWorkspace](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.msbuild.msbuildworkspace) for project/solution loading via design-time builds
- Full Roslyn API surface: [CompletionService](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.completion.completionservice), [SymbolFinder](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.findusages.symbolfinder), [Renamer](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.rename.renamer), CodeFixProviders, [Classifier](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.classification.classifier)
- Incremental compilation via Roslyn's immutable snapshot model (Solution → Project[] → Document[])
- Custom RPC interface over named pipes / Unix domain sockets with [MessagePack](https://msgpack.org/) serialization

**Tier 3 — F# Sidecar (FCS)**

- Long-running .NET process hosting [FSharp.Compiler.Service](https://www.nuget.org/packages/FSharp.Compiler.Service) v43.12+
- [FSharpChecker](https://fsharp.github.io/fsharp-compiler-docs/reference/fsharp-compiler-codeanalysis-fsharpchecker.html) for parsing, checking, and semantic queries
- MSBuild's design-time build for project cracking: the F# compiler task reports each framework's exact options ([NETFX-PROJECTS-FSHARP])
- [FSharpLint](https://github.com/fsprojects/FSharpLint) for linting
- Same RPC interface and transport as the C# sidecar

### [SHARPLSP-ARCHITECTURE-CACHING] Cache Ownership

Rust-host salsa MUST be the only memoization mechanism. Sidecars and clients MAY retain authoritative compiler, document, protocol, and rendered UI state, but MUST NOT cache feature results. LRU, dictionary/map-backed, sidecar-local, client-local, and other ad-hoc result caches are forbidden.

### [SHARPLSP-ARCHITECTURE-SYNTAX-BRANCHES] Conditional Branches in Syntax

The host's C# syntax answers (outline, folding, selection, linked editing, statement stops) MUST treat every branch of `#if … #elif … #else … #endif` as code at its own position. Which branch a project builds is the compiler's to know, and one file may build under several frameworks. Where the branches do not form one program together, such as two headers for the same declaration, that conditional reads as its first branch alone and costs the others nothing.

An open document is parsed once per text. Every syntax request answers from that tree.

### [SHARPLSP-WORKSPACE-FOOTPRINT] Workspace Footprint

SharpLsp MUST NOT write into a workspace unless a feature the user invoked needs it. Startup, requests and shutdown create nothing, `.sharplsp` included. A folder holding no .NET project or solution never gets `.sharplsp`: its profiler exports go to the per-user temp directory.

### [SHARPLSP-ARCHITECTURE-PATHS] Path Handling

Every tier handles paths in exactly ONE module. All path logic lives there and nowhere else; code outside it calls the module and never repeats its logic.

| Tier | Path module |
|---|---|
| Rust host | `src/sharplsp/src/paths.rs` |
| C# and F# sidecars | `SharpLsp.Sidecar.Common.NativePaths` |
| VS Code extension | `src/editors/vscode/src/paths.ts` |

The module owns, for its tier:

- **Normalisation:** fully qualifying a path, collapsing `.` and `..` segments, unifying separators, and stripping Windows extended-length prefixes (`\\?\`, `\\?\UNC\`, see [GitHub #110]).
- **Identity:** whether two spellings name one file, and the comparer every path-keyed map, set and dictionary is built with. There is ONE identity per tier, decided once in the module; no caller picks a case rule of its own. Names differing only in case are one file, except in a directory the module has probed and found to tell case apart ([SCRIPT-CLOSURE], GitHub #190), and that probe lives in the module too.
- **Resolution:** a relative path against a base directory.
- **Pieces:** the directory, file name and stem of a path, and whether it carries a given extension (`.csproj`, `.fsproj`, `.sln`, `.fsx`, …).
- **URIs:** conversion between native paths and LSP URIs, where the tier does it.

Outside the module, code MUST NOT call the platform path API (`System.IO.Path`, `std::path` string operations, `node:path`), compare paths with `StringComparison.OrdinalIgnoreCase` or a case fold, branch on `OperatingSystem.IsWindows()` for a path rule, or test an extension with a string suffix. A second helper that does any of this, in any file, is a defect: it is deleted and its callers routed through the module.

Rationale: MSBuild, Roslyn, FCS, the host's canonicaliser and the editor each spell one file differently (`..` segments, case, verbatim prefixes, separators), and every scattered comparison is a place where two of those spellings fail to match. [GitHub #110] and the F# reference wiring under [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES] were both bugs of that class.

Sidecar identity resolves symlinked ancestors on Windows and macOS in the shared comparer and `IdentityOf`. A link's target is resolved under its own resolved parent, because the target can lie beneath another link. Missing outputs retain their suffix beneath the resolved ancestor: an unbuilt project reference has the same identity through either spelling. Skill paths beneath linked directories follow the same rule. Normalized protocol paths retain the spelling the editor opened; comparing aliases must never redirect an edit into another document. Generated temporary paths use their physical spelling so SDK restore graphs have consistent project keys. Each existing resolved segment is memoized for one second, so path-keyed lookups and per-document scans probe the disk once per path, not once per segment on every call. Missing entries are not memoized: a link created after a path lookup must be followed immediately. Nothing exists beneath a missing directory, so a missing path costs one disk probe however many of its segments are missing, and an entry's existence is read from the same probe that detects a link. A file link is read again on every call, so a retargeted file link is seen at once. File names and stems are compared and sorted by spelling (`SpellingComparer`), never through link resolution.

Unix socket relocation uses UTF-8 byte length and a 103-byte ceiling, fitting macOS as well as Linux. A missing parent still fails to bind; relocation never turns an invalid endpoint into a successful connection elsewhere.

Code implementing this section cites `[SHARPLSP-ARCHITECTURE-PATHS]`.

### [SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS] Config yes, feature flags never

| | Verdict |
|---|---|
| Configuration so a user can turn something **off** (`sharplsp.toml`, editor settings: which verifiers run, code lenses, a timeout) | 👍 Allowed |
| A flag that keeps **backwards compatibility** or **legacy behaviour** alive (old option names, compatibility modes, deprecated paths, migration shims) | ❌ Burned with max prejudice, together with the code it guards |

There is no backwards compatibility in SharpLsp. A change replaces the old behaviour outright; it never ships beside it behind a switch. Nothing decides at build or run time whether code exists: no cargo `[features]`, `optional = true` dependency, `#[cfg(feature = …)]` or `--features`/`--all-features`, no `features = [...]` on an lspkit dependency, no `#if` build symbol in the sidecars, no setting that hides unfinished code. Every module is compiled in and always on; unfinished code is finished or deleted. Breaking the build is mandated: a change replaces the old code outright, lets the compiler find every caller and fixes them all in the same change. No change ever adds a flag, shim or alias to keep the build compiling.

### [SHARPLSP-ARCHITECTURE-NO-LEGACY] Legacy code is illegal

Legacy code is illegal in SharpLsp, and building on it is illegal too. Legacy code is SharpLsp functionality or logic that was decided against at some point: it does not match the specs, survives only for backwards compatibility, or is superseded by a newer path. It is deleted on sight, and removing a flag removes the legacy code behind it. Formats and tools that .NET users have today, such as `.sln` solutions and MVC Razor, are not legacy and are never described that way. A change that touches legacy code replaces or deletes it first, in the same change, and never adds a feature, fix, test or caller on top of it. Nobody copies, wraps, adapts to or routes around legacy code.

### [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL] Nothing is experimental

"Experimental" is banned as a description of any SharpLsp feature, setting, command or API, and so is every synonym: beta, preview, unstable, work in progress. A feature works, with tests that prove it, or it does not go into the pull request. The ban covers code, UI text, specs, plans, docs, release notes and pull requests.

The one exemption is the LSP protocol's own field name: `ServerCapabilities.experimental` is where the protocol puts capabilities it does not define, and says nothing about their quality.

### [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED] No half-baked features

A feature is finished and proven, or it does not go into the pull request. There are no stubs, buttons that do nothing, settings nothing reads, or gaps left for a follow-up. New features and the UI meet the same bar as the core.

Every workflow of a feature needs all of these before it merges:

| Requirement | What it means |
|---|---|
| Assertions | Each step of the workflow asserts all of its visible state: results, UI text, icons, enablement, files on disk, diagnostics and messages sent |
| Input permutations | Every input and setting is exercised in F# and C#: valid, empty, malformed, missing tool, untrusted workspace, cancelled, stale, repeated, symlinked and non-ASCII paths, on every OS |
| Proofs | State machines, ordering, bounds and parsing rules have a proof about the shipped code: Kani on the Rust itself, or a model in `src/proofs` whose printed table a test replays on the code. A model that nothing replays does not count ([PROOF-GUARD]). What a view shows for each state is a function, so UI state counts too |
| End-to-end UI | Every command, menu, button, prompt, dismissal and error path is driven in a real editor, as a user drives it |

### [SHARPLSP-ARCHITECTURE-NO-NEW-PACKAGES] No new packages

SharpLsp and lspkit publish no new packages. New functionality becomes a module of a crate or npm package that already ships: lspkit's verification engine is `lspkit_server::verify` and its UI is the `verify` export of `@nimblesite/lsp-profiler-ui` (lspkit's spec states the same rule as `CRATE-LAYOUT-NO-NEW-PACKAGES`). SharpLsp depends only on lspkit's existing crates, `lspkit`, `lspkit-server` and `lsp-profiler`, and its one npm package.

### [SHARPLSP-ARCHITECTURE-STATE] State

No tier has global state. Every piece of mutable state is a signal in ONE root object per tier. The entry point builds the root and passes it down; code reaches state only through the root it was handed.

| Tier | Root | Signal |
|---|---|---|
| Rust host | `HostState`, handled as `Host` (`src/sharplsp/src/host_state.rs`) | `Signal<T>` (`src/sharplsp/src/signal.rs`) |
| VS Code extension | `App` (`src/editors/vscode/src/app.ts`) | `Signal<T>` (`@preact/signals-core`) |
| C# sidecar | `CSharpState : SidecarState` (`src/sidecars/SharpLsp.Sidecar.CSharp/CSharpState.cs`) | `Signal<T>` (`src/sidecars/SharpLsp.Sidecar.Common/Signal.cs`) |
| F# sidecar | `FSharpWorkspaceState : SidecarState` (`src/sidecars/SharpLsp.Sidecar.FSharp/FSharpWorkspace.fs`) | the same `Signal<T>` |
| Profiler engine | none: one command per process, its output handed down from `Cli.Run` | none |

- **Banned:** a mutable `static`, a lazily filled one (`OnceLock`, `LazyLock`, `OnceCell`), a thread-local or task-local, and any static holding a lock, an atomic, a cell or a concurrent map. Constants are not state.
- **Ownership:** each feature declares the type of its own part; the root gathers the parts. A cache is state: it lives in the root like everything else.
- **Access:** a signal is read and changed through a closure, so no guard escapes. A change is visible to the next read and wakes whoever waits for it. Code never updates a signal from inside an update of the same signal.
- **Isolation:** two roots in one process share nothing. Each test builds its own root, so tests run in parallel without seeing each other.
- **Lifetime:** state dies with its root. A connection that ends frees everything it held.
- **Enforced:** every tier's build fails on a new global: clippy's disallowed types and macros with the host's source gate, the ESLint rule `sharplsp/no-module-state`, and `NoStaticStateTests`, which reads the compiled C# and F# assemblies.
- **Upstream globals:** a library that keeps state for the whole process (FCS's file system, FSharpLint's rules, Serilog's logger) is wrapped in one place, on the library's own object, never mirrored in a static of ours.

Rationale: state no signature mentions hides who changes it, outlives the connection it belongs to, and makes tests pass or fail by the order they run in.

### [SHARPLSP-ARCHITECTURE-STRUCTURED-EDITS] Structured File Edits

Every edit to an MSBuild project, props or targets file goes through the C# sidecar's `Microsoft.Build.Construction.ProjectRootElement` with formatting preserved: package references in `PackageEditor`, compile items in `CompileItemEditor`, for `.csproj` and `.fsproj` alike. The Rust host and the editors only route the request ([NUGET-BROWSER-SPEC](NUGET-BROWSER-SPEC.md), [SE-ADD-FILE-REQUEST]). Comments, conditions, child elements, attribute order and line endings survive every edit.

Production source MUST NOT write a project, props, targets, solution or extension manifest as one string: no string concatenation, `.replace()`, regex or line splicing. `make _lint-vsix` runs `src/build/ci/structured-file-writes.mjs`, which fails on a whole-file write of such a file outside tests and fixtures.

### [SHARPLSP-ARCHITECTURE-IPC] IPC Transport Protocol

Communication between the Rust host and .NET sidecars uses a custom binary RPC protocol:

| Property | Specification |
|---|---|
| Transport | Named pipes (Windows) / Unix domain sockets (Linux, macOS) |
| Serialization | [MessagePack](https://msgpack.org/) via [rmp-serde](https://crates.io/crates/rmp-serde) (Rust) and [MessagePack-CSharp](https://github.com/MessagePack-CSharp/MessagePack-CSharp) (.NET) |
| Framing | 4-byte little-endian length prefix + MessagePack payload |
| Concurrency | One active host-to-sidecar request per connection; request IDs provide exact correlation, while a single connection driver dispatches interleaved server-initiated notifications |
| Cancellation | Dedicated cancel notification matching LSP `$/cancelRequest` semantics |
| Performance target | <500µs round-trip overhead (excluding compiler work) |

The detailed frame ownership, correlation, notification, health, and poisoning rules are normative in [SIDECAR-LIFECYCLE-SPEC.md](SIDECAR-LIFECYCLE-SPEC.md).

### [SHARPLSP-ARCHITECTURE-ROUTING] Request Routing Strategy

The Rust host classifies every incoming LSP request and routes it to the fastest handler:

| Category | Handler | Latency Target | Examples |
|---|---|---|---|
| Syntax-only | Rust (tree-sitter) | <5ms | documentSymbol, foldingRange, selectionRange, linkedEditingRange |
| Semantic | Sidecar (Roslyn/FCS) | <200ms | completion, hover, definition, references, rename, codeAction, diagnostics |
| Hybrid | Rust + Sidecar | <100ms | semanticTokens (tree-sitter for structure, sidecar for classification) |
| Memoized | Rust-host salsa | <1ms | Repeat requests for unchanged inputs |

Key optimization: on every keystroke, tree-sitter re-parses in <1ms and provides immediate feedback for syntax-level features, while semantic requests are coalesced with a debounce window (`server.debounce_ms`, default 150ms) before dispatching to sidecars. Stale in-flight semantic requests are cancelled when superseded.

Hover, definition, type definition, declaration, implementation, references and document highlight run off the input loop, so an edit or a `$/cancelRequest` reaches the host while a compiler still works on one of them:

- **Memoized.** Their answers live only in the Rust-host salsa memo ([SHARPLSP-ARCHITECTURE-CACHING]). A position holding no symbol answers `null` from the syntax tree, before any of this.
- **Debounced.** A request that arrives inside the debounce window after a `textDocument/didChange` waits the window out before it reaches a compiler. A request that arrives outside it is dispatched at once: the window never delays reading code.
- **Superseded.** A `didOpen`, `didChange` or `didClose` of a request's own document ends every such request that arrived before it: its compiler exchange is cancelled and it answers `ContentModified` (`-32801`), which clients drop silently. While the user types, each keystroke's requests therefore end inside the window without a compiler round trip. A request is never superseded by another position's request, because clients ask about several positions at once.
- **Asked again.** Clients do not retry these requests, so nothing but the request's own document may fail one. A solution switch or a lost-watcher-event rescan cancels the compiler exchange in flight, and the host asks again itself after a short pause, for up to thirty seconds. The bound is time, never a number of attempts: a reload re-arms the watcher, and a watcher under load reports lost events many times a second, each ending the attempt in flight at once. Each attempt stays cancellable, and an edit of the document during the wait still ends the request.
- **Cancelled.** `$/cancelRequest` ends the compiler exchange and answers `RequestCancelled` (`-32800`).

No request waits on a compiler from the input loop ([#237](https://github.com/Nimblesite/SharpLsp/issues/237)). The loop answers a syntax query (`documentSymbol`, `foldingRange`, `selectionRange`, `linkedEditingRange`) from its own tree where the language has a grammar, and hands every other document query to the same cancellable background lane as hover and navigation:

- the outline of a Razor document, and of an F# document once its workspace has loaded (the loop draws it from the tree while it loads);
- a Razor document's folds, selection ranges and linked tags;
- `textDocument/prepareRename`;
- `workspace/symbol`, which costs one compiler round trip per open F# document on every keystroke of the search, and which a newer keystroke's `$/cancelRequest` now ends at once;
- the extension's own compiler requests: `sharplsp/adjacentMember`, `sharplsp/targetFramework`, `sharplsp/razor/htmlProjection` and `sharplsp/project/compileItems`.

The NuGet requests (`sharplsp/nuget/targets`, `search`, `versions`, `installed`, `updatePreview`, `install`, `uninstall`, `unused`, `consolidate`), the compile-item edits (`sharplsp/project/addCompileItem`, `removeCompileItem`, `reorderCompileItems`) and the reference an import quick fix adds wait on nuget.org, the `dotnet` CLI, a restore lane or a project edit, so each answers from its own task too. A switch of a project's active target framework (`sharplsp/setTargetFramework`) leaves the loop the same way: its task switches the compiler, drops the navigation memo, publishes the open documents again and only then announces the change. So does each step of a hot reload (`sharplsp/hotReload`): it changes the running program's baseline, so a reload, a solution switch or a `$/cancelRequest` never ends one, and the editor always learns what the compiler did ([DEBUG-FEATURES-HOT-RELOAD]). So do `completionItem/resolve` and `codeAction/resolve`, which finish a choice the user made: a compiler gives an action out once and holds only its newest completion lists, so neither is ever ended by a reload or asked twice, and an accepted completion is answered from the list it came from even when a later one overtook it ([SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN]). The requests that change what a compiler answers from (the compile-item edits, the import's reference, `install`, `uninstall`, `consolidate`, the framework switch and a hot reload step) take a place in one queue on the input loop before they leave it, so they run one at a time in the order they arrived: "add a file, then reorder it" reaches the compiler in that order. `src/proofs/WriteQueue.lean` proves, of a model of that queue, that a write starts only after every earlier one ended, that one runs at a time, that the queue never stalls and that the loop never waits to join it. The model prints every state of up to three writes with the writes that may start and end there (`docs/models/write-queue-conformance.json`, which `make _proofs-lean` diffs against the model), and `nuget/lanes_model_tests.rs` brings the shipped queue (`queue_write`, `WriteTurn::wait`) to each of those sixteen states and checks that exactly those writes start and that the rest then run in arrival order, so the model and the queue cannot drift apart unnoticed; `dispatch/off_loop_tests.rs` checks the queue through real requests. An edit or a close never waits for a busy compiler either: while a compiler works on a request or opens a workspace, the host keeps the changed path, and the next request to that compiler hands over the latest buffer (or the closed file's disk text) before it is answered (`src/proofs/EditorHandOver.lean` proves it of a model: every request sees the latest text of every path, and only the latest is handed over, once; an idle compiler takes whatever it was still owed before it is told an edit; a hand-over the compiler dies in keeps every path it did not deliver; opening a workspace sends the buffers it lists, and an edit that lands while they are on their way is owed like any other. The model prints 286 scripts of up to seven acts on two paths with the state after each act (`docs/models/editor-hand-over-conformance.json`, which `make _proofs-lean` diffs against the model), and `sidecar/manager/hand_over_model_tests.rs` plays each on the shipped `SidecarManager` and checks the compiler's texts, the owed paths and whether the compiler is busy. Outside the model are the compiler that replaces a dead one, closed files, and an edit an idle compiler dies on, which stays owed; `sidecar/manager/busy_edit_tests.rs` checks the last two, and lands edits in the middle of a replay). A close hands the file back to disk, whether the client pulls its diagnostics or takes them pushed: the compiler is sent the file's disk text, so it never keeps answering from text nobody edits any more. A closed file that is gone has none, so the compiler is sent an empty text and still drops the buffer it kept (GitHub #753); a file that exists but cannot be read now is reported, blanks nothing, and stays owed until it can be read. A settings change is the same: the analyzer policy, the log level and the diagnostic policy travel to each compiler from their own task, one at a time per compiler, and each push reads the live value when its turn comes, so a compiler that was busy through several changes ends on the latest. A compiler busy with one of them therefore never delays the next message: an edit, a cancellation, or a request for the other language. These queries are cancelled by `$/cancelRequest` and asked again after a reload like the rest, but a change of their own document does not end them: clients ask a syntax query again after an edit. A failure answers as the request's own error with its reason.

### [SHARPLSP-ARCHITECTURE-SIDECARS] Sidecar Lifecycle Management

The normative state machine and platform contract are in [SIDECAR-LIFECYCLE-SPEC.md](SIDECAR-LIFECYCLE-SPEC.md).

- **Startup:** A per-language supervisor lazily launches one direct, version-matched sidecar process, using a new current-user-only IPC endpoint for every generation. `READY` identifies the generation, process, protocol, and effective bound endpoint; semantic readiness follows workspace bootstrap.
- **Health monitoring:** The connection driver pings only while `Ready` and idle (every 5s, with a 2s response budget). An in-flight request is governed by its own deadline and cannot race a second transport-locking health caller.

#### [SHARPLSP-ARCHITECTURE-SIDECARS-TIMEOUT] Request Timeouts

Every host-to-sidecar request carries a response budget: 600s for `workspace/open` and 120s for everything else. A request that exceeds its budget fails, poisons the IPC connection, and terminates the contained sidecar process tree, so a late response cannot reach the next caller.

- **Crash recovery:** Startup and runtime failures share one exponential backoff sequence (1s, 2s, 4s, up to 30s). A replacement generation replays workspace, configuration, and current VFS document state before becoming ready. Only Rust-host salsa query results MAY provide explicitly stale graceful degradation.
- **Isolation and containment:** C# and F# supervisors, backoff, endpoints, and process trees are independent. Windows Job Objects and Unix process groups/parent-death handling prevent orphaned sidecars and compiler descendants.
- **Shutdown:** The sidecar flushes a correlated shutdown acknowledgement before cancelling its loop. The host allows up to 5s for clean exit, then terminates and reaps only that generation's contained process tree.

### [SHARPLSP-ARCHITECTURE-PROJECTS] Project System

Project evaluation MUST handle SDK-style and legacy `.csproj`/`.fsproj` files, multi-targeting, [Directory.Build.props](https://learn.microsoft.com/en-us/visualstudio/msbuild/customize-by-directory), [Directory.Packages.props](https://learn.microsoft.com/en-us/nuget/consume-packages/central-package-management), [global.json](https://learn.microsoft.com/en-us/dotnet/core/tools/global-json), conditional symbols, and NuGet resolution.

- **C# projects:** [MSBuildWorkspace](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.msbuild.msbuildworkspace) ([Microsoft.CodeAnalysis.Workspaces.MSBuild](https://www.nuget.org/packages/Microsoft.CodeAnalysis.Workspaces.MSBuild) + [Microsoft.Build.Locator](https://github.com/microsoft/MSBuildLocator)) performs design-time builds to extract source files, references, and compiler options.
- **F# projects:** MSBuild's design-time build reports the F# compiler's own command line per target framework — defines, references and sources in compile order, which is semantically significant in F# ([NETFX-PROJECTS-FSHARP]). No third-party project cracker is involved.
- **Mixed solutions:** Both sidecars load their respective projects from the same `.sln` or `.slnx` solution file. Cross-language project references are resolved via binary reference (compiled DLL), not source-level.
- **Solution files:** SharpLsp treats `.sln` and XML `.slnx` as first-class solution inputs. Shared sidecar code reads both formats through `Microsoft.VisualStudio.SolutionPersistence` and exposes a neutral `solution/read` DTO so host/editor code does not parse solution text.
- **File watching:** The Rust host watches .csproj, .fsproj, .sln, .slnx, Directory.Build.props, Directory.Packages.props, NuGet.config, and global.json for changes. On change, the affected sidecar is notified to reload the project model.
- **Multi-targeting:** Projects targeting multiple TFMs (e.g., `net8.0;net48;netstandard2.0`) present multiple analysis contexts. SharpLsp exposes a custom LSP extension for users to select the active TFM, defaulting to the first.
- **Project-less files:** A `.cs` [file-based app](https://learn.microsoft.com/en-us/dotnet/core/sdk/file-based-apps), a `.csx` Roslyn script, and a `.fsx` F# script are all first-class editing targets with no owning project. Their compilation closure is derived from the root file — `#:include` for file-based apps, `#load` for scripts — and never from the containing directory. See [SCRIPTING-FILEBASED-SPEC.md](SCRIPTING-FILEBASED-SPEC.md).

#### [SHARPLSP-ARCHITECTURE-PROJECTS-OWNERSHIP] Each Sidecar Builds Only Its Own Projects

A design-time build writes generated files under the project's `obj/<configuration>/<framework>/` — for F#, `<Name>.AssemblyInfo.fs` among them. Two builds of one project at once race on those files, and the loser fails with "being used by another process". So each project has exactly ONE owner that ever design-time-builds it:

- The F# sidecar owns every `.fsproj`. The C# sidecar MUST NOT design-time-build one — neither because a solution lists it nor because a C# project references it. It knows an F# project only as the DLL that project last built, per [DEFINITION-CROSSLANG].
- Roslyn's `MSBuildWorkspace` loads any `.fsproj` it meets, so the C# sidecar registers each reachable F# project as an empty placeholder in the `ProjectMap` Roslyn resolves projects through, before loading. Roslyn takes the placeholder instead of building, and the placeholder is then replaced by the F# DLL.
- Violating this shows as an F# project that silently falls back to its `<Compile>` items — no references, no defines — whenever the two sidecars load the solution at the same moment.

#### [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] Choosing the Solution to Open

The host sends one path to each sidecar's `workspace/open`. When that path is a directory, the C# sidecar discovers a target under it: an unambiguous `.sln`, `.slnx`, or `.csproj` is opened directly. Discovery **never guesses** between several nested solutions — a monorepo root holding `app/App.sln` and `other/Other.sln` is ambiguous, and guessing would silently load the wrong half of the repository.

The VS Code extension discovers `.sln` and `.slnx` files in the workspace. It opens the sole solution automatically. With several solutions it presents a picker, then sends the selected solution file to **both** sidecars through `sharplsp/loadSolution`. Cancelling leaves the choices visible in Solution Explorer. A sidecar's directory-discovery error must never replace this selection flow. A configured `csharp.solution_path` (below) settles the choice before any of this: the extension reads it from `sharplsp/configuration`, loads that solution and asks nothing, so the Solution Explorer and the Test Explorer show the solution the server already opened. A stale entry is no choice, and the selection flow runs as if it were unset.

`csharp.solution_path` in `sharplsp.toml` resolves that ambiguity by naming the solution to open, absolute or relative to the workspace root:

```toml
[csharp]
solution_path = "app/App.sln"
```

The host resolves the setting and sends the **solution file** rather than the root, so the sidecar opens it without running discovery at all. The setting falls back to workspace-root discovery when unset, and when it names a path that is not an existing file — a stale or misspelled entry degrades to auto-discovery instead of wedging the workspace on a path that cannot load.

`csharp.solution_path` is also an editor setting. The client layer ([CONFIG-RESOLUTION]) sets it like any other key and wins over `sharplsp.toml`. The client sends that layer twice:

- **`initializationOptions`**, shaped like `workspace/didChangeConfiguration` settings (`{ "sharplsp": { … } }`). The host reads it before the eager `workspace/open`, so a solution chosen in the editor opens first time. Zed sends `lsp.sharplsp.settings` here and as its workspace configuration. Invalid options are dropped with a warning, as a rejected settings change is.
- **`workspace/didChangeConfiguration`**. When a change moves the resolved target, the host reopens the C# sidecar on it without a restart; a change that leaves the target where it was reopens nothing. Targets compare through the host's path module ([SHARPLSP-ARCHITECTURE-PATHS]).

When the C# `workspace/open` fails, the host shows a `window/showMessage` error (type 1) carrying the sidecar's reason. For a root that discovery refuses to guess for, that reason names every competing solution and `csharp.solution_path`. A client that settles the choice itself declares `initializationOptions.solutionPicker: true`, as VS Code does, and is shown no such error: its picker is the selection flow.

**What opens before any document.** A configured `csharp.solution_path` is opened by both compilers, so the F# compiler loads that solution's projects and never every project under the folder; a project outside it is not restored or loaded on the user's behalf ([PERF-PROGRESSIVE-LOAD]). When `csharp.solution_path` is unset, a client may supply `initializationOptions.solutionPath` (for example, the solution the workspace last opened): when it names an existing file, both compilers open that exact solution on startup without scanning or restoring the folder root. A client declaring `initializationOptions.solutionPicker: true` with neither a configured nor a remembered solution settles the choice via its picker and `sharplsp/loadSolution`, so startup does not run a recursive F# folder-glob restore of unrelated projects outside the chosen solution. Without `solutionPicker` or an explicit solution, each compiler opens the root: discovery for C#, every project beneath it for F#. A `sharplsp/loadSolution` that is a compiler's first successful open starts that compiler's health monitor and warm-up, as an eager open does.

A reopen after a failed first open starts the sidecar's health monitor, which runs at most once per sidecar.

#### [SHARPLSP-ARCHITECTURE-PROJECTS-DISCOVERY] Walking the Workspace for Projects

Recursive discovery (the C# sidecar's solution search, the F# sidecar's `.fsproj` search) never enters `bin`, `obj`, `node_modules`, or any dot-directory (`.git`, `.vs`, `.vscode-test`). Those hold build output, package caches and copies of solutions, never one the user opens: counting them turned a repository root into hundreds of "competing" solutions, and walking them cost seconds per pass. A project or solution file git ignores is left out too ([DIAG-CONFIG-OWNED-SOURCES]). A directory reparse point (junction or symlink) is not followed, so a link cycle cannot loop the walk.

The C# sidecar walks the tree **once** per `workspace/open`: the same walk yields the target, or the competing solutions when it refuses to guess. What sits in the opened folder itself is the target — its solution (the one named after the folder, of several), else its project — and nothing nested beneath competes with it. Only when the folder holds neither does a sole nested solution become the target, and several nested solutions compete. The walk is `NativePaths.WorkspaceFiles`, in the tier's path module ([SHARPLSP-ARCHITECTURE-PATHS]).

Without a solution, all discovered C# projects load into the same workspace, including
nested siblings of a root project. They are restored before loading; an explicit
project path still selects that project and its references. Multiple projects never
fall back to loose-file analysis (#575).

A solution the walk picks does not own the tree: the standalone projects the same walk
met load beside the solution's own projects, deduplicated, so a monorepo solution that
lists one project no longer hides its siblings (#575). A project nested inside a listed
project's own directory is that project's fixture or sample, not a sibling: it does not load
on open and is adopted when one of its files is opened. Only the solution's own projects
are restored on open; the projects beside it load as they stand, because the tree may hold
projects mid-build or mid-delete, and restoring one of those stalled the whole open. The solution loads
first, in one batch where the rule below allows; its unlisted siblings load after it,
so they never cost the batch. An explicit solution — `csharp.solution_path` or
`sharplsp/loadSolution` — still opens exactly what was named, without a walk. The F#
sidecar given the workspace root loads every discovered `.fsproj` the same way, listed
or not; opening a file outside every loaded project additionally adopts its owner
([SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING], [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING]).

#### [SHARPLSP-ARCHITECTURE-PROJECTS-LOAD] Loading a Solution into Roslyn

Roslyn's `MSBuildProjectLoader` starts and tears down a BuildHost process for every `LoadProjectInfoAsync` call, so loading a solution project by project pays that start once per project (NLog, 15 projects: 21.5s one by one, 8s in one batch). A solution from which **no F# project is reachable** — listed, or referenced by a C# project however deep — is therefore loaded in one `LoadSolutionInfoAsync` batch through one BuildHost.

When an F# project is reachable, the C# sidecar uses a `ProjectMap` with an empty placeholder per F# project so Roslyn never design-time-builds F# projects ([SHARPLSP-ARCHITECTURE-PROJECTS-OWNERSHIP], #309). For mixed solutions whose C# and VB roots share an SDK pin, a temporary SDK project sends those roots through one Roslyn BuildHost. If batching cannot load every root, or the roots use separate SDK pins, Roslyn loads each root in turn through the same placeholder map. The temporary project uses a private extension so it never triggers a workspace reload.

#### [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES] F# Projects That Reference F# Projects

The F# sidecar loads every `.fsproj` of the solution, and each file answers from the project that compiles it, with that project's defines and references. The first project stays the workspace's own for anything that needs one project.

A `<ProjectReference>` from one loaded F# project to another is an FCS in-memory reference (`FSharpReferencedProject.FSharpReference`), never its built DLL:

- a solution nobody has built still checks clean;
- an unsaved edit in the referenced project reaches the project that uses it;
- go-to-definition lands in the referenced project's source.

Which build of the referenced project is read depends on where the reference comes from:

- **MSBuild resolved it**, on a multi-targeted project's design-time command line ([NETFX-PROJECTS-FSHARP]). MSBuild picks the build of the referenced project that the referencing project's framework compiles against, and that need not be the referenced project's own active framework. Its `ReferencePathWithRefAssemblies` item names that build: the `-r:` path, the project (`MSBuildSourceProjectFile`) and the framework (`NearestTargetFramework`). The referenced project's design-time options for that framework are read in memory under that exact `-r:`, and no `-r:` is added. They are built once, at load or at the switch that needs them. When MSBuild cannot report them, the reference stands on its DLL.
- **The options do not carry it**, because hand-built options never carry an F# one. It reads the referenced project's current options under a `-r:` added for it.

References are wired transitively. A cycle, which MSBuild refuses anyway, stops at the project already being wired. The reference graph is read once per load, and the options are wired where they are used, so a framework switch ([NETFX-CONTEXT]) is followed without reloading. Each framework's options carry a project id of their own, so FCS keeps one builder per project AND framework: the build another project reads and the build the project answers from coexist, and an unsaved edit is notified to every build of the project that compiles the file, so neither goes stale. The checker keeps 200 builders, as FsAutoComplete does. FCS's default of three suits an editor checking one project at a time; a builder evicted during a project-wide query is rebuilt from scratch by the next one, which made every code lens on FsToolkit's core library take 14–20 s.

A project-wide query spans the project that declares its subject and every loaded project that reads that one in memory, through whichever build of it MSBuild picked, because a use there of a symbol from the declaring project counts. This covers references, rename, code lens counts, incoming calls and subtypes. A project that still reads it as a DLL, because its build could not be produced, sees it as last built and is not searched. Checking every project of a large solution on every request stalled the whole server. The first such query checks each reader once; every later one is answered from the builders the checker keeps, references and counts included, never by checking each file of the scope again. After an unsaved edit in the declaring project, references and incoming calls check the declaring project fresh and query each reader through its cached background item key store (`FindBackgroundReferencesInFile(..., canInvalidateProject = false)`), so an edit in the declaring project does not re-check every reader; a reader's own edits still refresh immediately. Rename keeps the exact whole-project check so it never misses a use. Code lens counts keep it too: the key store answers one symbol per reader file, and a lens counts every definition of its file, so reading it there asks the compiler once per definition and reader file, which took 6.5 s against 0.33 s for eighty definitions read by 135 files (`FSharpBackgroundReferencesTests`). Dead code is judged by the file's own project: a symbol that is not public cannot be used from another project, and a public one is reported only in monorepo mode, where the in-memory readers count too. A rename that comes from the other language has no F# file to anchor on, so it walks every loaded project. A C# project that an F# project references is compiled in memory ([SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES]); a C# project reads an F# one as its DLL ([DEFINITION-CROSSLANG]).

#### [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-CSHARP-REFERENCES] F# Projects That Reference C# Projects

A `<ProjectReference>` from a loaded F# project to a C# project is compiled in memory with Roslyn, never read from its built DLL:

- a solution nobody has built still checks clean;
- a saved edit in the C# project reaches F# on the next check, without a build;
- go-to-definition, type definition and declaration land in the C# source ([DEFINITION-CROSSLANG]).

An F# project that references a C# project always loads from MSBuild's design-time command line, even with one framework, because only MSBuild knows which build of the C# project that framework compiles against. Its `ReferencePathWithRefAssemblies` item names the C# project, the framework MSBuild picked and the `-r:` path, as for an F# reference ([SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES]). A design-time build of the C# project for that framework reports the C# compiler's command line (`CscCommandLineArgs`), and Roslyn compiles its sources against its references. A C# project it references in turn is compiled the same way and read from that compilation. A cycle, which MSBuild refuses anyway, is refused. Each C# build is prepared once per project and framework, at load or at the framework switch that needs it.

Roslyn emits a metadata-only image that tolerates errors in method bodies, and FCS reads that image under the exact `-r:` MSBuild wrote, so the F# command line is unchanged. The compilation first runs the C# source generators that the command line's `/analyzer:` assemblies hold, as the build does. A project that polyfills .NET Framework through one, such as PolySharp writing `IsExternalInit` for an `init` accessor, emits nothing without them, and F# would read a DLL nobody built.

A build is stamped with the newest last-write time of its project file, its sources and the builds it reads. When the stamp moves, Roslyn compiles again and FCS reads the new image. When the changed sources no longer emit, the last image stays and the log says why. A build that has never emitted, because a signature names a type that does not resolve, leaves F# on the built DLL until it does, and its compilation still answers navigation: definition lands in the C# source, never in decompiled code. Unsaved C# edits live in the C# sidecar, so F# sees a C# edit once it is saved.

Definition finds the declaration in Roslyn's compilation by the documentation id both compilers give it (FCS's `XmlDocSig`, Roslyn's `DocumentationCommentId`) and lands on its first location in source.

When MSBuild cannot report the command line, or Roslyn cannot emit an image at all, the reference stands on its DLL and a warning names the project and the reason. A DLL that does not exist is left for the compiler to report.

A design-time build whose project file is removed while it runs is abandoned at once: its process tree is stopped and the build reports the removal. MSBuild can otherwise wait forever on a project removed under it, and the F# sidecar answers one request at a time, so a test fixture deleted at the end of its suite held every F# request for the full three-minute design-time bound.

#### [SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING] F# Files Outside the Loaded Solution

A file no loaded F# project compiles still answers, from the project that owns it (#414). When the editor opens or edits such a `.fs` or `.fsi` file, the F# sidecar looks for its owner: the nearest `.fsproj`, in the file's directory or a parent, whose `<Compile>` items list the file. It loads that project in the background beside the workspace's own, exactly as a solution project loads, with its references prepared. The workspace's projects stay loaded and keep answering.

A valid selected solution without F# projects is an empty language slice, not a reason to disable owning-project discovery. Its first adopted F# owner activates the compiler slice after its references are ready. Publishing the completed owner emits the normal diagnostic refresh, including its unopened sources; the other language's selected projects remain loaded.

The load runs once per owner, however many edits arrive while it runs. It never blocks the edit that started it, because the host forwards edits synchronously. A file with no owner answers as before, from the workspace's first project. The log names the project loaded and the file that needed it, or why it could not load.

#### [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING] C# Files Outside the Loaded Solution

C# follows the F# rule above. When the editor opens or edits a `.cs` file that no loaded project compiles, the C# sidecar finds its owner: the first `.csproj`, in name order, in the nearest directory at or above the file that holds one. An SDK project compiles every `.cs` file beneath it.

The owner loads in the background into the same Roslyn solution:
- F# projects it reaches load as placeholders ([SHARPLSP-ARCHITECTURE-PROJECTS-OWNERSHIP]).
- A project the solution already holds is linked, never loaded twice.

Opening a file never restores or builds a project the workspace did not load:
- An owner with no `obj/project.assets.json` is not loaded. The edit fails with a message naming the owner and `dotnet restore`.
- A restored owner loads with `$(OutDir)` in the sidecar's scratch folder. A design-time build creates its output folder, and the user's own output folders must stay exactly as they built them ([DEBUG-FEATURES-LAUNCH-BUILD]).
- A restored owner loads under the path its restore recorded (`project.restore.projectPath` in `obj/project.assets.json`) when that names the same file. One project has several spellings: a link, or a Windows drive letter that editors lowercase (`d:`) while builds and the file system say `D:`. A design-time build under another spelling rewrites `obj` inputs that spell the path, such as `build_property.ProjectDir` in the generated `.editorconfig`, a `CoreCompile` input, so the user's next build recompiled the project.

The edit that started the load is held and applied once the project lands, so hover, completion and navigation answer from the owner. The load runs once per owner and never blocks the edit. A project that is already loaded is never reloaded. The log names the project and the file, or why it could not load.

### [SHARPLSP-ARCHITECTURE-BINARIES] Binary Layout and Installation

Every per-platform VSIX MUST bundle `sharplsp`.

**Per-platform VSIX layout:**

The binary lives at:

```
bin/<platform>/sharplsp        (Unix)
bin/<platform>/sharplsp.exe    (Windows)
```

| Platform | Binary path inside VSIX |
|----------|------------------------|
| `darwin-arm64` | `bin/darwin-arm64/sharplsp` |
| `linux-x64` | `bin/linux-x64/sharplsp` |
| `linux-arm64` | `bin/linux-arm64/sharplsp` |
| `win32-x64` | `bin/win32-x64/sharplsp.exe` |
| `win32-arm64` | `bin/win32-arm64/sharplsp.exe` |

**Shipwright resolution order for `sharplsp`:**

1. `sharplsp.lspPath` user setting — absolute path override
2. `SHARPLSP_LSP_PATH` env var — CI and dev overrides
3. `SHARPLSP_BINARY_DIR` env var — directory override
4. **Bundled** (`bin/<platform>/sharplsp[.exe]` inside `extensionPath`) ← **default for all users**
5. PATH — system-installed `sharplsp`
6. Package manager — Homebrew (macOS/Linux), Scoop (Windows)

**Sidecar install locations:**

Sidecars are framework-dependent .NET 10 executables bundled under `bin/all/`; a missing runtime or sidecar is an activation failure.

| Artifact | VSIX path | Resolver sources |
|---|---|---|
| C# sidecar | `bin/all/sharplsp-sidecar-csharp` | user setting, environment variable, bundled, PATH |
| F# sidecar | `bin/all/sharplsp-sidecar-fsharp` | user setting, environment variable, bundled, PATH |

**Version checking (`--version` flag):**

All three binaries support `--version` and print their version to stdout:

```
$ sharplsp --version
sharplsp 0.1.0

$ sharplsp-sidecar-csharp --version
sharplsp-sidecar-csharp 0.1.0

$ sharplsp-sidecar-fsharp --version
sharplsp-sidecar-fsharp 0.1.0
```

Extensions use this output to verify all versions before starting.

### [SHARPLSP-ARCHITECTURE-EXTENSIONS] Editor Extension Binary Strategy

Binary resolution is handled exclusively by `@nimblesite/shipwright-vscode` (`activateDeploymentToolkit`). Extensions MUST NOT hand-roll binary resolution.

On activation, the VS Code extension follows this sequence:

1. **Shipwright resolves `sharplsp`:** Checks user setting → env vars → bundled binary → PATH → pkgmgr. The bundled binary is the default path — it always exists in a valid VSIX install.
2. **Shipwright resolves sidecars:** Checks user setting → env vars → bundled `bin/all/` sidecar → PATH. Bundled sidecars are the default for VSIX installs.
3. **Version verification:** Shipwright probes each resolved binary with `--version` and compares against the manifest's `expectedVersion`.
4. **Start LSP client:** Pass the resolved `sharplsp` path to `LanguageClient`. Never hardcode a path.

#### [SHARPLSP-ARCHITECTURE-EXTENSIONS-SIDECAR-ENV] Sidecar Environment Overrides

`SHARPLSP_CSHARP_SIDECAR_PATH` and `SHARPLSP_FSHARP_SIDECAR_PATH` take precedence when they name an existing path. A missing override path MUST emit a warning and continue with PATH, installed-layout, and development-build resolution.

**Missing required components fail activation:**

When any required component step above fails — version mismatch, binary not found, missing .NET 10, or `--version` returns garbage — the extension MUST:

- Show a clear, user-facing error message explaining what happened and how to fix it (e.g., "SharpLsp: sharplsp v0.1.0 required but v0.0.9 found.")
- Fail activation instead of starting without C# or F# support
- MUST NOT block the editor's main thread or event loop
- MUST release resources after partial initialization

These requirements apply to every editor extension.

**Version contract:**

| Component | Version source | `--version` output format |
|---|---|---|
| `sharplsp` | `Cargo.toml` via `env!("CARGO_PKG_VERSION")` | `sharplsp X.Y.Z` |
| C# sidecar | `.csproj` AssemblyVersion | `sharplsp-sidecar-csharp X.Y.Z` |
| F# sidecar | `.fsproj` AssemblyVersion | `sharplsp-sidecar-fsharp X.Y.Z` |
| VS Code ext | `package.json` version field | N/A (not a CLI) |
| Zed ext | `extension.toml` version field | N/A (not a CLI) |

All versions MUST be kept in sync across all components. A release tags all components at the same version. Extensions MUST check the binary version matches their own version before starting the server.

**Test requirements:**

Every editor extension MUST have e2e tests that prove:
1. `sharplsp --version` returns the correct format and version
2. When the version matches, the extension starts the server successfully
3. When the version mismatches, the extension shows a user-facing error and does NOT freeze the editor
4. When the binary is missing, the extension shows a user-facing error and does NOT freeze the editor

The Rust binary MUST have a test that proves:
1. `--version` prints the correct format: `sharplsp X.Y.Z` where X.Y.Z matches `Cargo.toml`
2. The process exits with code 0

## [SHARPLSP-TECHNOLOGY] Technology Stack

### [SHARPLSP-TECHNOLOGY-RUST] Rust Host Crates

| Crate | Version | Purpose |
|---|---|---|
| [lsp-server](https://crates.io/crates/lsp-server) | 0.7.9 | LSP event loop and message dispatch ([rust-analyzer](https://github.com/rust-lang/rust-analyzer)'s own scaffold) |
| [lsp-types](https://crates.io/crates/lsp-types) | 0.97.0 | LSP 3.17 protocol type definitions |
| [salsa](https://crates.io/crates/salsa) | 0.24.0 | Incremental computation framework (memoized queries, dependency tracking) |
| [tree-sitter](https://crates.io/crates/tree-sitter) | 0.27.3 | Incremental parsing runtime |
| [tree-sitter-c-sharp](https://github.com/tree-sitter/tree-sitter-c-sharp) | 0.25.0 | C# grammar (C# 1–15 including unions and extensions, based on Roslyn grammar) |
| [tree-sitter-fsharp](https://github.com/ionide/tree-sitter-fsharp) | 0.3.13 | F# grammar (F# 9+ and `.fsi` signatures) |
| [interprocess](https://crates.io/crates/interprocess) | latest | Named pipes / Unix domain sockets |
| [rmp-serde](https://crates.io/crates/rmp-serde) | 1.3.1 | MessagePack serialization with [serde](https://serde.rs/) |
| [tokio](https://tokio.rs/) | 1.x | Async runtime for non-blocking I/O |
| [serde](https://serde.rs/) / [serde_json](https://crates.io/crates/serde_json) | 1.x | JSON handling for LSP protocol |
| [tracing](https://crates.io/crates/tracing) | 0.1.x | Structured logging |
| [opentelemetry-otlp](https://crates.io/crates/opentelemetry-otlp) / [tracing-opentelemetry](https://crates.io/crates/tracing-opentelemetry) | 0.33 / 0.34 | OTLP export of spans and metrics ([SHARPLSP-TECHNOLOGY-TELEMETRY]) |
| [notify](https://crates.io/crates/notify) | 7.x | Cross-platform filesystem watcher |
| [dashmap](https://crates.io/crates/dashmap) | 6.x | Concurrent runtime state; MUST NOT store memoized feature results |

#### [SHARPLSP-LINTS-MEMORY-SAFETY] Memory-Safety Lints

Every Rust manifest (the workspace root and the Zed extension) carries one block of rustc and clippy memory-safety lints: unsafe code, raw pointers, transmutes, uninitialised or dangling memory, FFI and layout, drop and forget order, locks, reference counting and memory footprint. Every entry is `deny`, so a violation fails clippy and CI. Rust is pinned to 1.100.1 (`rust-toolchain.toml`, CI, the devcontainer).

- The block is the same list, in the same alphabetical order, as in lspkit, Deslop and Osprey. Lints are only ever added, and to every workspace at once.
- The Zed crate repeats the list in full, because it is not a member of the workspace.
- Code satisfies a lint; it does not suppress it. For example, a guard is released with an explicit `drop(guard)` after its last use, and a discarded value is consumed with `drop(value)`, never `let _ = value`.

### [SHARPLSP-TECHNOLOGY-TELEMETRY] OpenTelemetry Export

The Rust host exports request spans and metrics over OTLP/HTTP (binary protobuf) to a collector the operator names: a collector on the developer's machine, or a team's own backend.

- **Off by default.** Export starts only when the environment names an endpoint with `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` or `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT`, the standard OpenTelemetry variables; every other `OTEL_*` setting (headers, timeout, batch delay, metric interval) is honoured by the exporters. With no endpoint named nothing leaves the process, no span is created, and log lines are unchanged. SharpLsp never exports to a SharpLsp-operated service.
- **Spans.** `lsp.request` per LSP request, with `rpc.method`; inside it, `sidecar.request` per compiler exchange, with `sidecar` and `rpc.method`. The service name is `sharplsp`.
- **Metrics.** `sharplsp.request.duration` (histogram, milliseconds) and `sharplsp.requests` (counter), each by `rpc.method` and `outcome` (`ok` or `error`).
- **Content.** Methods, compiler names, outcomes and durations only: never document text, per the logging rules.
- **Shutdown.** Buffered spans and metrics are flushed when the server exits; a collector that cannot be configured or reached is reported on stderr and never fails the server.

Implementation: [telemetry.rs](../../src/sharplsp/src/telemetry.rs).

### [SHARPLSP-TECHNOLOGY-CSHARP] C# Sidecar Packages

| Package | Version | Purpose |
|---|---|---|
| [Microsoft.CodeAnalysis](https://www.nuget.org/packages/Microsoft.CodeAnalysis) | 5.3.0 | Roslyn compiler platform (syntax, semantic model, diagnostics) |
| [Microsoft.CodeAnalysis.CSharp.Workspaces](https://www.nuget.org/packages/Microsoft.CodeAnalysis.CSharp.Workspaces) | 5.3.0 | C# workspace services |
| [Microsoft.CodeAnalysis.CSharp.Features](https://www.nuget.org/packages/Microsoft.CodeAnalysis.CSharp.Features) | 5.3.0 | IDE features: completions, code fixes, refactorings |
| [Microsoft.CodeAnalysis.Workspaces.MSBuild](https://www.nuget.org/packages/Microsoft.CodeAnalysis.Workspaces.MSBuild) | 5.0.0 | MSBuild project/solution loading |
| [Microsoft.Build.Locator](https://github.com/microsoft/MSBuildLocator) | latest | MSBuild installation discovery |
| [ICSharpCode.Decompiler](https://github.com/icsharpcode/ILSpy/tree/master/ICSharpCode.Decompiler) | latest | Decompiled metadata source navigation |
| [MessagePack-CSharp](https://github.com/MessagePack-CSharp/MessagePack-CSharp) | latest | IPC serialization |

### [SHARPLSP-TECHNOLOGY-FSHARP] F# Sidecar Packages

| Package | Version | Purpose |
|---|---|---|
| [FSharp.Compiler.Service](https://www.nuget.org/packages/FSharp.Compiler.Service) | 43.12.201 | F# compiler services (parsing, type checking, IDE features) |
| [FSharpLint.Core](https://github.com/fsprojects/FSharpLint) | latest | F# linting diagnostics |
| [FSharp.Analyzers.SDK](https://github.com/ionide/FSharp.Analyzers.SDK) | latest | Third-party F# analyzer support |
| [MessagePack-CSharp](https://github.com/MessagePack-CSharp/MessagePack-CSharp) | latest | IPC serialization |

### [SHARPLSP-TECHNOLOGY-SIDECAR-PUBLISH] Sidecars Publish as Portable IL

Both sidecars publish framework-dependent and platform-neutral: one build serves every platform, as the `bin/all` layout of the VSIX and the `dotnet tool` packages of [BINARY-DEPLOYMENT] require. ReadyToRun (`PublishReadyToRun`) is not used. It was measured and rejected:

| Measured (macOS arm64, .NET 10, median of 5) | IL | ReadyToRun |
|---|---|---|
| Launch to first C# hover, restored project | 1168 ms | 1178 ms |
| Launch to first F# hover, script | 1041 ms | 1055 ms |
| Sidecar process start (`--version`) | 21 ms / 26 ms | 21 ms / 28 ms |
| Published size, C# / F# | 55 MB / 63 MB | 109 MB / 134 MB |

A sidecar is ready about 75 ms after it is spawned; what follows is project evaluation and compilation, which precompiled code does not shorten. ReadyToRun would double the download, need one build per platform, and need `PlatformTarget=AnyCPU` to compile the C# sidecar against the Razor compiler assemblies at all. Revisit only with a measurement that shows otherwise.

## [SHARPLSP-FEATURES] Feature Specification

Both C# and F# columns require full support unless noted.

### [SHARPLSP-FEATURES-INTELLIGENCE] Code Intelligence

| Feature | LSP Method | C# API (Roslyn) | F# API (FCS) | Priority |
|---|---|---|---|---|
| Auto-completion | `textDocument/completion` | [CompletionService.GetCompletionsAsync()](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.completion.completionservice.getcompletionsasync) | GetDeclarationListInfo() | P0 |
| Completion resolve | `completionItem/resolve` | [CompletionService.GetDescriptionAsync()](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.completion.completionservice.getdescriptionasync) | GetDeclarationListInfo (detail) | P0 |
| Completion edit semantics | `textDocument/completion` | `GetDefaultCompletionListSpan` + trailing-ident extension → `textEdit` — `[SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-EDIT]` | `QuickParse.GetPartialLongNameEx` island + trailing-ident extension → `textEdit` — `[SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-EDIT]` | P0 |
| Hover / Quick Info | `textDocument/hover` | See [HOVER-SPEC.md](HOVER-SPEC.md) | See [HOVER-SPEC.md](HOVER-SPEC.md) | P0 |
| Signature help | `textDocument/signatureHelp` | Semantic model: member group + bound symbol — `[SHARPLSP-FEATURES-INTELLIGENCE-SIGNATURE-HELP]` | GetMethods() | P0 |
| Parameter hints | `textDocument/signatureHelp` | Same (active parameter tracking) | Same (active parameter tracking) | P0 |
| Inlay hints (types) | `textDocument/inlayHint` | Type inference display | Type inference display | P1 |
| Inlay hints (params) | `textDocument/inlayHint` | Parameter name hints | Parameter name hints | P1 |
| Inline values | `textDocument/inlineValue` | Debugger expression eval | Debugger expression eval | P2 |

#### [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-EDIT] Completion Edit Semantics

Every completion item returned by either sidecar carries an explicit LSP `textEdit`, not just an `insertText`. Its range is the identifier span **at the caret** — the typed prefix to the left of the cursor *plus any identifier characters that already follow it on the same line*. Accepting an item therefore **replaces** that identifier instead of being appended to it: completing `WriteLine` at `Console.|WriteLine` yields `Console.WriteLine`, never `Console.WriteLineWriteLine` (GitHub #178). Without a `textEdit` the editor falls back to its own word-boundary heuristic, which appends after a member-access trigger character and duplicates the identifier.

The C# sidecar derives the span from [`CompletionService.GetDefaultCompletionListSpan`](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.completion.completionservice.getdefaultcompletionlistspan) extended over trailing identifier characters; the F# sidecar derives it from the FCS partial-name island (`QuickParse.GetPartialLongNameEx`) with the same trailing-character extension. The `NewText` is the item's insert text. The Rust host maps the flat sidecar edit onto `CompletionItem.textEdit` in `src/sharplsp/src/semantic/completion.rs`.

#### [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN] Completion From Unopened Namespaces

Both sidecars complete types from namespaces the file has not imported, and resolving such an item adds the import. C# uses Roslyn's import completion: the detail reads `(import) <ns>`, and resolve adds the `using`. F# passes FCS `GetDeclarationListInfo` the entities of the project's referenced assemblies and of its own signature ([FSharpEntityIndex.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpEntityIndex.fs)). An item from an unopened namespace then carries `DeclarationListItem.NamespaceToOpen`, and its detail reads `(open <ns>)` (GitHub #122).

- **Only for a typed prefix.** The references hold thousands of names. An unopened item is listed only once a prefix is typed, and only when its name starts with that prefix, ignoring case. Items in scope are listed as before. A bare position therefore lists what is in scope, while `StringBu` adds `StringBuilder (open System.Text)`.
- **Resolve adds the `open`.** The sidecar remembers which namespace each listed item needs. `completionItem/resolve` then returns one additional edit that inserts `open <ns>` where FCS places an `open` serving the completion's line: `ParsedInput.FindNearestPointToInsertOpenDeclaration`, below any blank lines. That is the same placement as the FS0039 fix. An item already in scope resolves to no edit.
- **Each item belongs to its own list.** Both sidecars number items on from one list to the next ([OfferedLists.cs](../../src/sidecars/SharpLsp.Sidecar.Common/OfferedLists.cs)), so the number an editor sends back names one item of one list, however late it arrives. The newest four lists are held; an item of an older one resolves to no edit, never to another item's import (GitHub #756). A compiler that restarts numbers from zero again, so an item offered before the restart is not told apart from a newer one. `SharpLsp.Sidecar.Common.lean` (`Offers`) proves it of a model: an item is answered from its own list or not at all, and is answered while fewer than four lists followed it. `ProofConformanceTests` replays all 976 rows of the model's table on the shipped code.
- **Built ahead.** Each referenced assembly's entities are built once per workspace and rebuilt when the assembly file changes. The background warm-up ([SHARPLSP-FEATURES-WARM-UP]) builds them after checking each project, one assembly at a time, so a preempting request waits for at most one assembly and the first completion does not pay for the build.

The same entities serve the FS0039 "Add 'open X'" fix ([ANALYZERS-FSAC-CODEFIX-COMPILER]). The fix offers each namespace that declares the undefined name, as FCS's `TryFindInsertionContext` reports it, provided the entity fits the name's position (`ParsedInput.GetEntityKind`): a type where a type is expected, and an attribute even when written without its `Attribute` suffix.

Tests:

- `CompletionListTests` (C#) and `FSharpCompletionOpenTests`;
- `FSharpNameFixTests` (the FS0039 cases);
- `FSharpMultiProjectTests` (the warm-up's entities);
- the F# sidecar IPC suite (`completion offers unopened types and resolve returns their open`);
- the VSIX suite `F# LSP — Completion` (`an unopened type completes with its namespace and resolves to its open`).

#### [SHARPLSP-FEATURES-INTELLIGENCE-SIGNATURE-HELP] Signature Help

Inside a call's argument list, both sidecars answer `textDocument/signatureHelp` with every overload the call could bind to. The Rust host (`src/sharplsp/src/signature_help.rs`) forwards the request to the document's sidecar and maps the positional wire shape — `signatures[{ label, parameters[] }]`, `activeSignature`, `activeParameter` — onto LSP `SignatureHelp`. F# resolves the overloads with FCS `GetMethods` ([FS-SIGHELP]). C# builds them from the semantic model (`SignatureHelpResolver`), because Roslyn's own signature-help providers are MEF components a headless workspace does not have; until it did, C# answered `null` for every call (GitHub #174).

1. **Where.** The innermost argument list the caret sits in: after its `(` and not past its `)`, or anywhere after the `(` while the call is still being typed. The token left of the caret decides, because the token at the caret may already belong to what follows an unfinished call. Anywhere else the answer is `null`.
2. **What.** Method groups (every accessible overload), delegate values (their `Invoke`), object creations — explicit and target-typed `new(…)` — (the created type's constructors) and `: base(…)`/`: this(…)` initializers.
3. **Which overload.** The one the call binds to; while it binds to none, the first that takes as many arguments as are typed.
4. **Which parameter.** The one a named argument names; otherwise the argument's position, counted by the commas before the caret, with every extra argument of a `params` array on its last parameter.
5. **Labels.** C# labels read `string Greeter.Greet(string name, int times)`, `Point(int x, int y)`, `string Func<int, string>(int arg)`. Every parameter label appears verbatim in its signature's label, because an editor highlights the active parameter by finding that text.

Tests: `SignatureHelpEndToEndTests` drives the real `WorkspaceManager` over a real program for overloads, the active parameter across commas and while typing, named arguments, constructors, delegates, framework overloads and the `null` cases. The host session e2e (`user_session_csharp.rs`) asserts the shape through real IPC.

### [SHARPLSP-FEATURES-NAVIGATION] Navigation

| Feature | LSP Method | C# API (Roslyn) | F# API (FCS) | Priority |
|---|---|---|---|---|
| Go to definition | See [DEFINITION-SPEC.md](DEFINITION-SPEC.md) | | | P0 |
| Go to declaration | See [DEFINITION-SPEC.md](DEFINITION-SPEC.md) | | | P0 |
| Go to type definition | See [DEFINITION-SPEC.md](DEFINITION-SPEC.md) | | | P0 |
| Go to implementation | See [DEFINITION-SPEC.md](DEFINITION-SPEC.md) | | | P0 |
| Find all references | `textDocument/references` | [SymbolFinder.FindReferencesAsync()](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.findusages.symbolfinder.findreferencesasync) | GetUsesOfSymbolInFile/Project() | P0 |
| Document highlights | `textDocument/documentHighlight` | SymbolFinder (scoped to doc) | GetUsesOfSymbolInFile() | P0 |
| Workspace symbol search | `workspace/symbol` | tree-sitter over open docs (host) | FCS document symbols via sidecar | P0 |
| Document symbols | `textDocument/documentSymbol` | tree-sitter structural extraction | FCS parse-tree structural extraction | P0 |
| Call hierarchy prepare | `textDocument/prepareCallHierarchy` | Symbol resolution | FCS symbol resolution | P1 |
| Incoming calls | `callHierarchy/incomingCalls` | SymbolFinder.FindCallersAsync() | Project-wide FCS symbol uses | P1 |
| Outgoing calls | `callHierarchy/outgoingCalls` | Semantic model invocation walk | FCS parse/check traversal | P1 |
| Type hierarchy prepare | `textDocument/prepareTypeHierarchy` | Symbol resolution | FCS entity resolution | P1 |
| Supertypes | `typeHierarchy/supertypes` | Base type and interface symbols | `BaseType` + `DeclaredInterfaces` | P1 |
| Subtypes | `typeHierarchy/subtypes` | FindDerivedClasses | Project entity scan | P1 |
| Breadcrumbs | `textDocument/documentSymbol` | Hierarchical symbol tree | Hierarchical symbol tree | P1 |
| Go to decompiled source | `textDocument/definition` ([DEFINITION-CSHARP-METADATA]) | [ICSharpCode.Decompiler](https://github.com/icsharpcode/ILSpy) | ICSharpCode.Decompiler | P1 |
| Go to source generator output | Custom: `sharplsp/generatorOutput` | GeneratorDriverRunResult | N/A | P2 |
| Go to related files | Custom: `sharplsp/relatedFiles` | Host, by file name ([SHARPLSP-FEATURES-NAVIGATION-RELATED]) | Host, by file name | P2 |
| Next / previous member | Custom: `sharplsp/adjacentMember` | Host, over the document symbol tree ([SHARPLSP-FEATURES-NAVIGATION-MEMBERS]) | Host, over the FCS symbol tree | P2 |

#### [SHARPLSP-FEATURES-NAVIGATION-RELATED] Go to Related Files

`sharplsp/relatedFiles` takes `{ textDocument: { uri } }` and answers `{ files: [{ uri, name }] }`: the files that belong with the document. They are the files in its directory that share its name up to the **first dot**, compared as paths compare ([SHARPLSP-ARCHITECTURE-PATHS]), without the document itself, sorted by path. `Form1.cs` relates to `Form1.Designer.cs` and `Form1.resx` but not to `Form10.cs`; `Lib.fs` to `Lib.fsi`; `Index.razor` to `Index.razor.cs` and `Index.razor.css`; `Main.xaml` to `Main.xaml.cs`. The rule names no extension, so it needs no upkeep as SDKs add file kinds. Directories are never related files. A document that stands alone, or is not on disk, answers an empty list. The host answers it itself, with no sidecar.

An interface and its implementations are related symbols, not related files: that is `textDocument/implementation` ([DEFINITION-SPEC.md](DEFINITION-SPEC.md)).

VS Code: `sharplsp.goToRelatedFile` (**Go to Related File**) opens the only related file at once, shows a picker titled `Go to related file` over several, and says `SharpLsp: this file has no related files.` when there is none. A dismissed picker opens nothing.

#### [SHARPLSP-FEATURES-NAVIGATION-MEMBERS] Next and Previous Member

`sharplsp/adjacentMember` takes `{ textDocument: { uri }, position, direction: "next" | "previous" }` and answers `{ position }`: where the neighbouring member's own name starts, or `null` past the last or first member. The members are the symbols of the document's outline at every depth, namespaces aside — the tree `textDocument/documentSymbol` answers, so tree-sitter for C#, the F# compiler for F# and the Razor compiler for Razor, and unsaved edits count. `next` is the first member whose name starts after the position; `previous` the last whose name starts before it, so from inside a body `previous` lands on that member's own name. With no engine for the document's language the request fails with the reason; it never answers `null` for that.

VS Code: `sharplsp.goToNextMember` and `sharplsp.goToPreviousMember` move the caret there and reveal it; past either end the caret stays put. No default key is bound.

### [SHARPLSP-FEATURES-DIAGNOSTICS] Diagnostics and Analysis

SharpLsp uses the LSP 3.17 **pull-diagnostics + workspace-refresh** model (`textDocument/diagnostic`, `workspace/diagnostic`, `workspace/diagnostic/refresh`), mirroring `Microsoft.CodeAnalysis.LanguageServer` (the engine behind C# Dev Kit). The Rust host never proactively pushes errors during workspace load — that is the only architecture that produces correct diagnostics while NuGet restore, source generators, and cross-project `CompilationReference`s are still resolving. A NuGet restore gate runs before `MSBuildWorkspace.OpenSolutionAsync` to eliminate the largest class of phantom CS0246s.

See [DIAGNOSTICS-SPEC.md](DIAGNOSTICS-SPEC.md) for the full specification, including the pull + refresh cycle, the NuGet restore gate, project filtering, and the truth guarantees SharpLsp makes (and doesn't make) about diagnostic completeness during workspace load.

SharpLsp also owns custom static analyzers that run through the same workspace diagnostics channel. The first rules detect unused public C# and F# code elements at solution scope, but only when `sharplsp.toml` explicitly marks the workspace as a monorepo. See [DIAGNOSTICS-STATIC-ANALYZERS-SPEC.md](DIAGNOSTICS-STATIC-ANALYZERS-SPEC.md).

### [SHARPLSP-FEATURES-REFACTORING] Code Actions and Refactoring

| Feature | LSP Method | C# API | F# API | Priority |
|---|---|---|---|---|
| Quick fixes (all Roslyn built-in) | `textDocument/codeAction` | CodeFixProvider registry | FSAC code fixes | P0 |
| Refactorings (all Roslyn built-in) | `textDocument/codeAction` | CodeRefactoringProvider registry | FSAC refactorings | P0 |
| Extract method | `textDocument/codeAction` | ExtractMethodCodeRefactoring | Custom implementation | P0 |
| Extract variable/constant | `textDocument/codeAction` | IntroduceVariableCodeRefactoring | Custom implementation | P0 |
| Extract interface | `textDocument/codeAction` | ExtractInterfaceRefactoring | Custom implementation | P1 |
| Inline variable/method | `textDocument/codeAction` | InlineMethodRefactoring | Custom implementation | P1 |
| Rename symbol | See [RENAME-SPEC.md](RENAME-SPEC.md) | [Renamer.RenameSymbolAsync()](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.rename.renamer.renamesymbolasync) | FCS rename support | P0 |
| Rename file to match type | `textDocument/codeAction` | Custom (sync filename ↔ type) | Custom (sync filename ↔ module) | P1 |
| Move type to file / nested type out ([REFACTOR-MOVE-TYPE]) | `textDocument/codeAction` | MoveTypeRefactoring + MoveTypeOutCodeRefactoringProvider | Custom implementation | P1 |
| Generate constructor | `textDocument/codeAction` | GenerateConstructor fix | Custom implementation | P0 |
| Generate equals/hashcode | `textDocument/codeAction` | GenerateEqualsAndGetHashCode | Custom implementation | P1 |
| Generate interface impl | `textDocument/codeAction` | ImplementInterface fix | ImplementInterface fix | P0 |
| Generate override | `textDocument/codeAction` | GenerateOverrides | Custom implementation | P1 |
| Add using/open directive ([REFACTOR-IMPORT]) | `textDocument/codeAction` | AddImport CodeFix | AddOpen CodeFix (FSAC) | P0 |
| Organize usings/opens | `textDocument/codeAction` | OrganizeImports | Custom open sorting | P0 |
| Convert between expression forms | `textDocument/codeAction` | Various Roslyn refactorings | "Convert pipeline to nested calls" / "Convert nested calls to pipeline" ([REFACTOR-FSHARP-PIPE]) | P1 |
| Surround with (try/catch, if, etc.) | `textDocument/codeAction` | Custom surround providers | Custom surround providers | P1 |
| Change signature | `textDocument/codeAction` | ChangeSignatureRefactoring | Custom implementation | P2 |
| Introduce parameter | `textDocument/codeAction` | IntroduceParameter refactoring | Custom implementation | P2 |
| Make field/property | `textDocument/codeAction` | EncapsulateField refactoring | Custom implementation | P2 |
| Convert auto-prop ↔ full prop | `textDocument/codeAction` | Roslyn property conversion | N/A | P1 |
| Convert method ↔ property | `textDocument/codeAction` | Custom implementation | N/A | P2 |
| Fix all & enforce rules ([FIXALL]) | `textDocument/codeAction`, `sharplsp.fixAll`, `sharplsp.nuget.fixAllVulnerable`, `source.fixAll.sharplsp` | Roslyn `FixAllProvider` + lossless `.editorconfig`/`Directory.Build.props` enforcement | FCS batch fixes (`SLSPF0101`–`0103`, `FS1182`, `FS0760`) + lossless enforcement | P0 |

#### [REFACTOR-NO-DIALOG] Actions That Need a Dialog

An action whose options come from an IDE dialog is never offered. Roslyn models these as `CodeActionWithOptions`, for example its own `Generate overrides...`, `Extract interface...`, `Generate constructor from members...` and `Change signature...`. LSP has no dialog, and a headless `MSBuildWorkspace` has no options service, so resolving one throws. Offering it anyway handed the client an action that always failed. Where it shared a title with a working action, as Roslyn's `Generate overrides...` does with [REFACTOR-OVERRIDE-HEADLESS], ordering decided which one the client got (GitHub #201). A dialog feature is offered once it has a headless implementation, and not before.

#### [REFACTOR-OVERRIDE-HEADLESS] Headless Override Generation

Roslyn's own "Generate overrides" is an editor feature: its member picker and the
implement/override services behind it are MEF components a headless host does not
have. The C# sidecar therefore builds the declarations itself
(`HeadlessOverrideCodeAction`, `HeadlessOverrideSyntax`).

1. **Where it is offered.** `Generate overrides...` is offered when the requested
   range touches a type declaration's identifier and at least one member is left
   to override.
2. **What it generates.** One override for every abstract, non-static, non-sealed
   member of every base class, walking the whole base chain, that the type does not
   already override. Each body throws `System.NotImplementedException`.
3. **Every member shape compiles.** Methods, generic methods with the constraint
   clauses their nullability annotations require (including nullability inside a
   constructed generic argument), read/write, get-only and init-only properties
   (an init accessor stays `init`), indexers, events, and unsafe pointer members.
   A non-public member keeps its accessibility.
4. **All or nothing.** If a required member is inaccessible from the type, or one
   of its accessors is, the action is not offered: a partial set of overrides
   would leave the type as uncompilable as before.

The action is verified by APPLYING it to a real MSBuild project and compiling the
result (`HeadlessOverrideGenerationTests`), not by checking that it is offered.

#### [REFACTOR-FSHARP-PIPE] F# Pipeline ↔ Nested-Call Conversion

Two F# refactorings over the untyped AST (`ParsedInput` / `SynExpr`), offered at the cursor of a `textDocument/codeAction` request. "Convert pipeline to nested calls" rewrites `x |> f |> g a` to `g a (f x)`: every stage keeps its own arguments and the piped value becomes the stage's last argument, parenthesised unless it is atomic (an identifier, a constant, or an already-parenthesised expression). "Convert nested calls to pipeline" rewrites `g a (f x)` to `x |> f |> g a`, taking the last argument of an application recursively while that argument is itself a parenthesised application. A pipeline binds looser than any operator, so one that replaces an operator operand is parenthesised: `1 + g a (f x)` becomes `1 + (x |> f |> g a)`. The exception is the head of a further `|>`, which is left-associative: `f x |> g` becomes `x |> f |> g`. Replacement text is assembled only from source text sliced by AST ranges — never by regex or string search ([FSharpPipeRefactoring.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpPipeRefactoring.fs), wired through the shared code-action pipeline in [FSharpCodeFixes.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpCodeFixes.fs)).

The action is withheld wherever the syntax shows the rewrite could change meaning, stop compiling or drop source:

- a stage holding a lambda, whose parameter types flow from the piped value only in pipeline order (FS0072 otherwise), or a stage that is neither a function reference nor an application;
- a method's argument list as the piped value (`M(a)`, `M (a, b)`, `M(name = v)`), because tupled, named, optional and ParamArray arguments bind only in place;
- a computation-expression body or a string literal, parenthesised or not, as the piped value (a format string type-checks only as a direct argument), and a head F# applies only in place (a bare prefix operator such as the `-` of `-x`, `nameof`, `reraise`) as a stage;
- an expression spanning lines, whose layout could not be reproduced, or holding a comment, which the AST slices would drop;
- anything inside a computation expression's `let!`/`use!`/`do!` right-hand side.

Each kind of conversion is offered for the outermost expression enclosing the cursor. A chain that cannot convert still lets the expressions inside its stages convert — a nested call in a lambda body — but never one of its stages or sub-chains alone, so no partial rewrite is offered. Every conversion is verified by applying the edit and re-checking that the file has no new FCS errors (`FSharpPipeRefactoringTests`).

#### [REFACTOR-MOVE-TYPE] Moving a Type

Three actions move or rename around a type declaration, all offered when the requested range touches the declaration's identifier. Each is verified by APPLYING it to a real MSBuild project and asserting on the files it produces (`MoveTypeToFileTests`, `MoveTypeOutTests`), never by checking that it is offered.

##### [REFACTOR-MOVE-TYPE-FILE] Move Type to Its Own File

Roslyn's `Move type to <Name>.cs` is offered for a top-level type in a file that holds more than one, or whose name differs from the file's. The new file sits beside the source file, in the same project folders, and holds: the source file's using directives, the same namespace shape (file-scoped stays file-scoped, block stays block, a blank line after a file-scoped namespace), and the declaration with its leading documentation and attributes. The source file keeps everything else, including every other type and its usings, and still parses. For a NESTED type the same action wraps the moved declaration in a `partial` copy of each enclosing type, as Visual Studio does; the type stays nested. Moving it out is [REFACTOR-MOVE-TYPE-OUT].

##### [REFACTOR-MOVE-TYPE-OUT] Move a Nested Type Out of Its Container

`Move 'Inner' out of 'Outer' to Inner.cs` is offered for a class, struct, record, interface or enum declared inside another type (`MoveTypeOutCodeRefactoringProvider`). It makes the type a top-level member of the enclosing types' namespace, in a new file named after it beside the source file, and it rewrites the whole solution to match:

1. **Accessibility.** `public` and `internal` keep their keyword. `private`, `protected`, `private protected`, `protected internal` and no modifier become `internal`: a nested type's default is `private`, which does not exist at namespace level.
2. **References to the moved type.** Every reference in every project, found with `SymbolFinder`, drops the container: `Outer.Inner` and `Outer<int>.Inner` become `Inner`; `Geo.Outer.Inner` and `global::Geo.Outer.Inner` become `Geo.Inner` and `global::Geo.Inner`. A reference that was already the bare name (inside `Outer`, or in a type derived from it) is left alone. Generic arguments, `typeof`, `nameof`, attributes, base lists and `using` aliases are all references.
3. **References from the moved type to its old container.** A bare reference to an accessible static member or sibling nested type of an enclosing type (`Helper()`, `Other`) is qualified (`Outer.Helper()`, `Outer.Other`), so it still resolves from outside.
4. **The new file.** As [REFACTOR-MOVE-TYPE-FILE]: the source file's usings, the same namespace shape, the declaration with its documentation and attributes, formatted at namespace level. The source file loses only the declaration (and its leading trivia).

##### [REFACTOR-MOVE-TYPE-REFUSED] When a Nested Type Cannot Be Moved Out

The action is NOT OFFERED when the move cannot be done mechanically, so the user never chooses a thing that cannot work:

- the type is `partial` (its other parts would be left behind);
- it uses a type parameter of an enclosing type (`T` has no meaning at namespace level);
- it refers to a `private`, `protected` or `private protected` member or nested type of an enclosing type (unreachable from outside), or to an instance member of one through an instance of the container that is itself inaccessible;
- the namespace already declares a type of the same name and arity, or a type of that name is visible there through a using (the bare name would bind to the wrong type);
- a file of the new name already exists beside the source file.

The provider resolves the action against a forked solution and compiles every project it changed. If the move introduced a compile error the preconditions did not foresee, the resolve FAILS with the first new error's message prefixed `Moving 'Inner' out of 'Outer' would not compile:` ([REFACTOR-NEVER-SILENT]); no partial edit reaches the client.

##### [REFACTOR-MOVE-TYPE-RENAME-FILE] Rename File to Match Type

Roslyn's `Rename file to <Name>.cs` changes a document's name and path, not its text. The sidecar expresses that as a document change with `RenameTo` set to the new path and no text edits; the host maps it to an LSP `RenameFile` resource operation. A resolve that would otherwise produce an empty edit fails with a reason ([REFACTOR-NEVER-SILENT]).

#### [REFACTOR-IMPORT] Bringing an Unresolved Name into Scope

When a name does not resolve, the lightbulb offers every reasonable way to bring it into scope. C# triggers on CS0246, CS0103, CS0234, CS0616 and CS1061; F# triggers on FS0039. Each way is a separate `quickfix`. Its title states the exact edit and what that edit brings into scope, so the user knows what will change before choosing. The candidates come from the compiler's symbols, never from the diagnostic's message text.

| Way | C# title | F# title |
|---|---|---|
| Import the namespace | `Add 'using N;' — imports every type in namespace N` | `Add 'open N' — imports every type and module in namespace N` |
| Import only the type | `Add 'using T = N.T;' — imports only the type N.T` | none: F# has no single-type import, so the fully qualified row serves |
| Fully qualify this use | `Change 'T' to 'N.T' — qualifies this one use; no using added` | `Change 'T' to 'N.T' — qualifies this one use; no open added` |
| Import a type's static members and nested types | `Add 'using static N.C;' — imports the static members and nested types of N.C` | `Add 'open type N.C' — imports the static members and nested types of N.C` |
| Reference another project of the solution | `Reference project P from Q.csproj and add 'using N;' — P declares N.T` | `Reference project P from Q.fsproj and add 'open N' — P declares N.T` |
| Add a package another project of the solution uses | `Add package Id V to Q.csproj (as in P.csproj) and add 'using N;'` | `Add package Id V to Q.fsproj (as in P.fsproj) and add 'open N'` |
| Install a well-known package | `Install package Id (latest stable from nuget.org) in Q.csproj and add 'using N;'` | `Install package Id (latest stable from nuget.org) in Q.fsproj and add 'open N'` |

`N` is the namespace, `T` the unresolved name, `N.T` the full name, `N.C` the type that declares a static member or nested type named `T`, `P` the other project or `Id` the package, `V` its version, and `Q` the project that owns the file. Each of the first four rows is offered when the target is already reachable from the file's project: its declaring assembly is a reference of the project, or the project itself declares it. The last three rows are in [REFACTOR-IMPORT-REFERENCE].

#### [REFACTOR-IMPORT-CSHARP] C# Import Fixes

Roslyn's `AddImport` and `FullyQualify` fixes stay the engine for the namespace and fully qualified rows, and they cover every syntactic position: base lists, attributes (`Obsolete` → `ObsoleteAttribute`), generic arity, extension-method receivers (CS1061) and static receivers. Their titles are rewritten from the change they make, not from Roslyn's title text. The change is read from the syntax tree: the `UsingDirectiveSyntax` the fix adds, or the qualified name that replaces the identifier. The alias row and the static row are SharpLsp's own:

- **Alias.** Offered for each namespace row whose namespace declares an accessible, non-generic type named exactly `T`. It inserts `using T = N.T;` among the file's other aliases. A generic type has no alias row, because an alias names one closed type.
- **Static.** Offered for each accessible static class `N.C` that declares a static member named `T` (method, property, field or event), and each type `N.C` that declares a nested type named `T`, up to three, ordered by full name. Static classes are found by walking the namespaces of the project and its references, with the walk cached per referenced assembly. Roslyn's declaration index (`SymbolFinder.FindDeclarationsAsync`) is not a member index: it finds `Vector128.Sqrt` but not `Math.Sqrt`. Nested types come from that index, which holds every type. A static method of a class that is not static, such as `Trace.WriteLine`, is not a candidate. Each candidate is kept only if the use, qualified with `N.C`, binds when it is bound speculatively in place. Members of `System.Object` and extension methods are excluded.

`MSBuildWorkspace` is not a host workspace, so Roslyn never searches unreferenced projects or other projects' references for `AddImport`. SharpLsp does that itself ([REFACTOR-IMPORT-REFERENCE]).

#### [REFACTOR-IMPORT-FSHARP] F# Import Fixes

F# gets every row C# gets except the alias row. The namespace row is `Add 'open N'`. It is placed where FCS's `FindNearestPointToInsertOpenDeclaration` puts it ([ANALYZERS-FSAC-CODEFIX-COMPILER]). The fully qualified row replaces the diagnostic's range with the entity's full name, as written in code (backticks kept). It is offered for every entity the namespace row would open, and also for an entity in an `[<AutoOpen>]` or `[<RequireQualifiedAccess>]` module that FCS's insertion context reaches. The static row (`open type N.C`) is offered for each accessible .NET or F# type that declares a static member or nested type named `T`, up to three, when the file's language version supports `open type` (F# 5+).

An FS0039 can land on either side of a dotted use. On .NET SDK 10.0.403 it lands on the unresolved name (`Task` in `Task.Delay(1)`). From SDK 10.0.404, FSharp.Core auto-opens a `Task` module, so `Task` binds to that module and the error lands on the member (`Delay`).

The member shape is re-anchored on its qualifier:

1. Walk the untyped syntax tree to the long identifier the diagnostic range sits in (`Task.Delay`).
2. Compute the rows above for its first identifier, keeping only types in an unopened namespace that have an accessible static member or nested type named like the flagged member (`System.Threading.Tasks.Task` has `Delay`).
3. Offer the result. The `open` goes to the same position as in the type shape. The fully qualified row replaces the whole long identifier (`Task.Delay` → `System.Threading.Tasks.Task.Delay`).

A misspelled member of a type already in scope (`Console.ReadLnie` with `open System`) is a typo, not a missing namespace. No unopened type declares that member, so no import row is offered for it.

#### [REFACTOR-IMPORT-REFERENCE] Names from Outside the Project's References

When the name is declared somewhere the file's project cannot reach yet, the fix adds the reference and the import together:

1. **Another project of the loaded solution.** The project, in the same language, declares a public type named `T`; the file's project does not reference it; and referencing it would not create a cycle (the other project does not already reference the file's project, directly or transitively). The fix adds `<ProjectReference Include="relative/path/P.csproj" />`.
2. **A package another project of the solution already uses.** Another project's references include an assembly that declares a public type `N.T`. That assembly belongs to a NuGet package, matched through the other project's `obj/project.assets.json` (the package whose `compile` items include the assembly). The fix adds that package at the same version, so the solution keeps one version.
3. **A well-known package.** A curated table, `SharpLsp.Sidecar.Common/References/WellKnownPackages.json`, maps the full names of commonly used types to the package that ships them, for packages no project of the solution references yet. The fix installs the latest stable version from nuget.org. Both sidecars read the one table.

Each of these three is an edit action that also carries a command. It resolves to the import edit, like any other action. It also carries the LSP command `sharplsp.addReferenceAndImport` with the arguments `{ title, reference: { kind: "project" | "package" | "compileOrder", projectPath, reference, version } }` (`compileOrder` is [REFACTOR-FSHARP-FILE-ORDER]). An LSP client applies an action's edit and then runs its command, so the import is in place first. The host then adds the reference through the MSBuild DOM:

1. A project reference goes through the C# sidecar's `project/addProjectReference`. It adds `<ProjectReference Include="relative/path/P.csproj" />`, or changes nothing if the project already references P.
2. A package goes through the `sharplsp/nuget/install` pipeline, which is aware of Central Package Management and restores in the background ([NUGET-XML-DOM]). An empty `version` resolves to the latest stable version on nuget.org.

If the reference cannot be added, the command fails with the reason ([REFACTOR-NEVER-SILENT]). The failure message says that the import is already in place and that Undo removes it. The host reloads the compilers when a project file changes on disk, so the diagnostic clears once the reference resolves. The command does not apply the import itself through `workspace/applyEdit`, because a client may answer that request `{ applied: false }` without telling the user.

#### [REFACTOR-FSHARP-FILE-ORDER] A Name a Later File Declares

F# compiles a project's files in order, so a name declared by a file further down the `Compile` list is not in scope: FCS reports FS0039, and no import can fix it. On FS0039 the F# sidecar parses each file the project compiles after the current one (through the overlay, so unsaved declarations count) and looks for the flagged name among the top-level declarations and their direct members; `module P.B` declares `B`. For each later file that declares it, the fix is offered, in compile order:

`Move B.fs above A.fs in App.fsproj — B.fs declares 'B' but compiles after A.fs`

When any later file declares the name, nothing outside the project is searched: the rows of [REFACTOR-IMPORT-REFERENCE] are not offered for it.

The action is its command alone. It carries the LSP command `sharplsp.addReferenceAndImport` with `reference: { kind: "compileOrder", projectPath, reference, version }`, where `reference` is the project-relative include of the file to move and `version` the include of the file it lands directly above. It also carries a present, empty `edit` and no `data`, so a client has nothing to resolve; the sidecars would refuse an edit with no changes ([REFACTOR-NEVER-SILENT]). The host moves the `Compile` item through the MSBuild DOM ([SE-REORDER-FILE-REQUEST]) and answers `Moved B.fs`, or `B.fs is already in place` when it already sits there. The host reloads the compilers when the project file changes on disk, so the diagnostic clears. A move that cannot be made fails the command with the reason; the VS Code message then says that the project file is unchanged.

#### [REFACTOR-NEVER-SILENT] Code Actions Never Fail Silently

An action the user chose either makes its change or tells the user it did not, why, and that the details are in the log. No tier may turn a failure into an empty edit, a `null` result or a log line at debug level:

- **Sidecars.** A resolve that cannot produce the action's change fails with a reason in plain words, and logs it at `Warning` with the action's title. The causes include: an unknown or expired action id, an action with no `ApplyChangesOperation`, an edit with no changes, and a change the edit cannot express (an added document with no path is placed at the path the project would give it, under the project directory and its folders; a project, metadata or analyzer reference change goes through [REFACTOR-IMPORT-REFERENCE]). A provider that throws while actions are listed is logged at `Warning` with the provider and the diagnostic id.
- **Host.** A sidecar failure on `codeAction/resolve` or `workspace/executeCommand` becomes an LSP error response (`RequestFailed`) that carries the sidecar's reason, never a `null` result. The same applies when no sidecar is running for the file's language.
- **VS Code.** The client hides failed requests (`revealOutputChannelOn: Never`), so middleware on `resolveCodeAction` reports each failed resolve once: `SharpLsp could not apply "<title>": <reason>. The details are in Output › SharpLsp.`, with a `Show Log` button that reveals the channel. The same message is shown, with the reason `the language server returned no changes`, when a resolved action carries neither an edit nor a command. An edit with no changes never reaches the client, because the sidecars and the host refuse it; the client cannot judge one itself, since VS Code's `WorkspaceEdit.size` counts text edits only and a rename-only edit has none. It is also shown, with the reason `the language server stopped before it answered; invoke the quick fix again`, when the client hands the action back unresolved without a cancellation, which it does when the connection closed under the request. A cancelled resolve is not a failure. The client's own command feature is off, because every SharpLsp command is registered by the extension. So the extension registers `sharplsp.addReferenceAndImport` itself, sends it to the server as `workspace/executeCommand`, and reports a failure the same way. That message adds that the import is already in place and that Undo removes it.

### [SHARPLSP-FEATURES-FORMATTING] Formatting

SharpLsp does **not** provide document formatting. Use dedicated formatters:

- **C#**: [CSharpier](https://csharpier.com/) — the community-standard opinionated C# formatter
- **F#**: [Fantomas](https://github.com/fsprojects/fantomas) via the [Ionide](https://ionide.io/) extension — the standard F# formatter

### [SHARPLSP-FEATURES-HIGHLIGHTING] Semantic Highlighting

| Feature | LSP Method | C# API | F# API | Priority |
|---|---|---|---|---|
| Full semantic tokens | `textDocument/semanticTokens/full` | [Classifier.GetClassifiedSpans()](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.classification.classifier.getclassifiedspans) | GetSemanticClassification() | P0 |
| Delta semantic tokens | `textDocument/semanticTokens/full/delta` | Incremental classification | Incremental classification | P1 |
| Range semantic tokens | `textDocument/semanticTokens/range` | Classifier (range-scoped) | GetSemanticClassification (range) | P0 |
| Keyword classes | `textDocument/semanticTokens/*` | `ClassificationTypeNames.ControlKeyword` → `controlKeyword` | Keywords left to the grammar | P0 |
| Regex pattern syntax | `textDocument/semanticTokens/*` | Pattern tokenizer over `[StringSyntax("Regex")]` arguments → `regexp` ([SHARPLSP-FEATURES-HIGHLIGHTING-REGEX]) | — | P2 |

**Keyword classes.** A flow-control keyword (`if`, `for`, `while`, `return`, `throw`, …) is a different token from every other keyword (`public`, `class`, `int`), as Visual Studio's "Keyword - Control" classification is. The legend carries a `controlKeyword` type after the standard ones, and the C# sidecar reports Roslyn's `ControlKeyword` classification as it; Roslyn's plain `Keyword` stays `keyword`. The VS Code extension declares `controlKeyword` with super type `keyword` and maps it to the TextMate scope `keyword.control`, so a theme paints it as its own grammar does (and as `keyword` where a theme has no `keyword.control` rule). Plain C# `keyword` tokens map to `keyword.other.cs` through language-scoped semantic mappings for C#, Razor, and aspnetcorerazor: VS Code's generic `keyword` fallback is `keyword.control`, which would otherwise paint declarations and predefined types as control flow. Colors come from the active theme; the extension never assigns RGB values or changes user color settings. FCS classifies symbols, not keywords, so an F# keyword carries no semantic token and the F# grammar's own keyword classes show through. F# module/local values use the standard `variable` category, module functions use `function`, member methods use `method`, property accessors use `property`, constructors use `class`, and operator tokens use `operator`. Symbol spans are recovered through the FCS lexer so a qualified member never recolors its receiver or punctuation.

### [SHARPLSP-FEATURES-CODE-LENS] Code Lens

Compiler-backed lens requests run outside the foreground protocol loop and share its request cancellation registry. Cancellation reaches the compiler checks across the complete reference-query scope, returns the standard cancellation error, and leaves later diagnostics and reference counts available in the same compiler process. Obsolete requests must not become successful empty lens lists.

A lens never holds up the user. Each compiler answers one request at a time, and a cold lens counts references across every project, so every other document request preempts the lenses queued or in flight on its compiler before it waits its own turn: the user waits on it, or, for a forwarded edit, the host's main loop does. The compiler observes the cancellation while it checks and while it counts. The preempted lens is answered `ServerCancelled` (`-32802`) with `retriggerRequest`, retryable exactly like superseded work, and the host asks the client to request lenses again (`workspace/codeLens/refresh`, when the client declared it); the compiler keeps the checks it finished, so each attempt gets further, and lenses settle once edits pause. An open document's diagnostics preempt a lens too, so errors never wait behind a count after an edit (#692). A background scan of whole projects and the host's own polling never do.

| Feature | LSP Method | C# API | F# API | Priority |
|---|---|---|---|---|
| Reference count | `textDocument/codeLens` | SymbolFinder.FindReferences() | GetUsesOfSymbol() | P1 |
| Implementation count | `textDocument/codeLens` | SymbolFinder.FindImplementations() | Custom implementation count | P1 |
| Test indicators | `textDocument/codeLens` | Test framework attribute detection | Test framework attribute detection | P1 |
| Run/debug test | `textDocument/codeLens` | Custom test runner integration | Custom test runner integration | P2 |
| Recent changes (git) | `textDocument/codeLens` | git log integration | git log integration | P3 |

#### [SHARPLSP-FEATURES-HIGHLIGHTING-REGEX] Regex Patterns in String Literals

A C# string literal that is a regular-expression pattern is not one flat `string` token: the pattern's syntax comes back as `regexp` tokens, and the literal text between stays `string`.

- **Which literals.** A literal passed to a parameter marked `[StringSyntax("Regex")]`, which covers every `Regex` constructor and static method. The semantic model decides, never the literal's text: the same characters in any other string stay one `string` token.
- **Which syntax.** Escapes (`\d`, `\.`, `\p{Lu}`, `\k<name>`, `\u0041`, backreferences), a whole character class (`[a-z]`, `[^0-9]`, a subtraction `[a-z-[aeiou]]`), a group's opening with its prefix (`(`, `(?:`, `(?=`, `(?<name>`, inline options) and its `)`, a comment group whole, quantifiers with their lazy `?` (`*`, `+?`, `{2,3}`), anchors `^` `$`, alternation `|` and `.`. A brace that is not a count (`{x}`) is literal text. The tokenizer does not validate: an unterminated construct runs to the end of the pattern.
- **Where it sits.** Token positions are source positions. In a verbatim literal `""` is one pattern character; in a regular literal each C# escape is one, so `"\\w"` is the regex escape `\w` spanning four source characters; a single-line raw literal maps one to one. A literal whose characters cannot be placed (multi-line, or a surrogate escape) keeps its one `string` token.
- Roslyn's own regex classifier is not exported by the assemblies the sidecar ships, so the public `Classifier` reports the literal as one span; the sidecar carves the `regexp` tokens out of it for full and range requests alike.

Implementation: `RegexLiteralTokens.cs`, `RegexPatternTokens.cs` and `SemanticTokensResolver.Carve`; `RegexHighlightingTests`.

### [SHARPLSP-FEATURES-WARM-UP] Background Warm-Up

The first solution-wide F# query on a freshly loaded workspace (Find All References, rename, a reference-count lens) type-checks every project before it answers. On an 11-project solution that took 13 s (GitHub #513). After every successful `workspace/open`, the host therefore has the F# compiler warm each loaded project's check as background work ([warm_up.rs](../../src/sharplsp/src/sidecar/manager/warm_up.rs), [FSharpWarmUp.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpWarmUp.fs)):

- **One project per request.** Each `workspace/warm` request checks one project, in project-path order, exactly as a solution-wide query checks it, and answers with how many projects the workspace holds. Diagnostic pulls therefore interleave between projects instead of waiting for the whole solution.
- **Preempted by every request.** The warm-up is background work in the same registry as code lenses ([SHARPLSP-FEATURES-CODE-LENS]). Because it is speculative, it yields further than a lens: every request to its compiler, whether a document request, a diagnostic pull, a lens or a `workspace/open`, cancels the warm-up request in flight before it waits its own turn. The only exceptions are the host's own document polling, which would otherwise never let it finish, and the walk itself. A warm-up blocked on a slow file read therefore never stalls a solution switch or a pull. The walk retries that same project after a pause of 0.5 s, doubling up to 8 s; the compiler keeps the checks it finished, so each attempt gets further.
- **One walk per workspace.** A newer open abandons the walk and starts again from the first project. A compiler failure other than a preemption stops the walk without retrying it. Only the F# compiler warms.
- **Again after edits settle.** An unsaved edit leaves the readers of the edited project answering project-wide queries from their last check (GitHub #314), so a reference count can miss a caller until something checks that reader again. Every buffer the F# compiler is handed therefore makes the workspace due for another walk. The walk waits until no buffer has been handed over for 30 s, then warms every project again; FCS re-checks only what the edit invalidated. That re-check is not cheap: on this repository's own three F# projects (Linux x64, 4 cores) it cost 13 to 16 s of processor time per edit, whether the edited file was compiled first or last, so an ordinary pause in typing must not start one. A buffer handed over meanwhile abandons that walk and the wait starts over. When a walk finishes and a buffer was handed over since the host last asked, it sends `workspace/codeLens/refresh` once, to clients that declared it, so the counts converge without a user action. That holds whichever walk the edit landed in, the open's own first walk included: on a large solution that walk takes minutes, and typing during it is the usual case. A walk with no edit since the last refresh, such as an open's, refreshes nothing.
- **Budgeted like an open.** One large project's check may legitimately take minutes, so a warm-up request has the `workspace/open` response budget ([SIDECAR-IPC-TIMEOUT]).

### [SHARPLSP-FEATURES-DEBUGGING] Debugging

See [DEBUGGING-SPEC.md](DEBUGGING-SPEC.md) for the DAP router and debug-sidecar contract.

### [SHARPLSP-FEATURES-TESTING] Test Discovery and Execution

| Feature | Protocol | Implementation | Priority |
|---|---|---|---|
| Discover tests ([xUnit](https://xunit.net/), [NUnit](https://nunit.org/), [MSTest](https://learn.microsoft.com/en-us/dotnet/core/testing/unit-testing-mstest-intro)) | Custom: `sharplsp/testDiscovery` | Test adapter protocol / [vstest](https://github.com/microsoft/vstest) | P1 |
| Run individual test | Custom: `sharplsp/testRun` | `dotnet test --filter` | P1 |
| Run test class/namespace | Custom: `sharplsp/testRun` | `dotnet test --filter` (scoped) | P1 |
| Debug individual test | DAP + `sharplsp/testDebug` | Launch with debugger attached | P2 |
| Test results inline | `textDocument/codeLens` | Pass/fail indicators on test methods | P2 |
| Continuous testing | Custom: `sharplsp/testWatch` | File watcher + selective re-run | P3 |
| Code coverage | Custom: `sharplsp/coverage` | [coverlet](https://github.com/coverlet-coverage/coverlet) integration | P3 |
| F# [Expecto](https://github.com/haf/expecto)/[FsCheck](https://github.com/fscheck/FsCheck) support | Custom: `sharplsp/testDiscovery` | Expecto test tree discovery | P1 |

### [SHARPLSP-FEATURES-WORKSPACE] Workspace Features

| Feature | LSP Method | Implementation | Priority |
|---|---|---|---|
| Solution/project loading | Custom: `sharplsp/openSolution` | MSBuildWorkspace + MSBuild design-time build ([NETFX-PROJECTS-FSHARP]) | P0 |
| Project dependency graph | Custom: `sharplsp/projectGraph` | MSBuild project reference analysis | P1 |
| NuGet package search | Custom: `sharplsp/nuget/search` | HTTP GET nuget.org v3 API, cross-ref installed | P2 |
| NuGet package versions | Custom: `sharplsp/nuget/versions` | HTTP GET nuget.org flat container API | P2 |
| NuGet installed packages | Custom: `sharplsp/nuget/installed` | `dotnet list <project> package --format json` | P2 |
| NuGet install package | Custom: `sharplsp/nuget/install` | `dotnet add <project> package` + sidecar reload | P2 |
| NuGet uninstall package | Custom: `sharplsp/nuget/uninstall` | `dotnet remove <project> package` + sidecar reload | P2 |
| Multi-TFM selection | Custom: `sharplsp/targetFramework` | Active TFM switching per project | P1 |
| File watching & reload | `workspace/didChangeWatchedFiles` | [notify](https://crates.io/crates/notify) crate + sidecar reload | P0 |
| Workspace diagnostics (pull) | `workspace/diagnostic` + `workspace/diagnostic/refresh` | Solution-wide error analysis via LSP 3.17 pull model + 2000ms-debounced refresh; primary diagnostic path (see [DIAG-ARCHITECTURE-PULL-REFRESH](DIAGNOSTICS-SPEC.md)) | P0 |
| Monorepo static analyzers | `workspace/diagnostic` partial results | SharpLsp-owned unused-public-code analyzers for C# and F#; gated by `workspace.repository_kind = "monorepo"` | P0 |
| NuGet restore gate | (internal, before `workspace/open`) | `dotnet restore` if `obj/project.assets.json` is stale; eliminates phantom CS0246 for NuGet types ([DIAG-RESTORE](DIAGNOSTICS-SPEC.md)) | P0 |
| Project init complete | Custom: `workspace/projectInitializationComplete` | Notification fired once per workspace open after restore + `MSBuildWorkspace.OpenSolutionAsync`; matches Roslyn LSP contract | P0 |
| Configuration | `workspace/didChangeConfiguration`, `sharplsp/configuration` | [.editorconfig](https://editorconfig.org/) + [shared TOML configuration](CONFIGURATION-SPEC.md) | P0 |

### [SHARPLSP-FEATURES-FSHARP] F#-Specific Features

F# inlay hints read as FSAC's: a definition's inferred type in the file's short
display names, after it, unless the source annotates it; each parameter name
before its own argument (a method's tupled arguments, a function's curried ones),
never on an operator; and a pipeline's input type before its `|>`. They come
from FCS's parsed applications and checked symbol uses, never a scan of the
source text (GitHub #389).

| Feature | LSP Method | Implementation | Priority |
|---|---|---|---|
| Pipeline hints | `textDocument/inlayHint` | FSAC pipelineHint | P1 |
| Signature file generation | Custom: `sharplsp/fsharpSignature` | FCS signature generation | P1 |
| Union case generation | `textDocument/codeAction` | Generate match cases from DU | P1 |
| Record stub generation | `textDocument/codeAction` | Generate record field stubs | P1 |
| Open statement management | `textDocument/codeAction` | Auto-open + organize opens | P0 |
| Computation expression support | `textDocument/completion` | CE-aware completions | P1 |
| Type provider navigation | `textDocument/definition` | Provided types and members land on the declaration that instantiates the provider ([DEFINITION-FSHARP-PROVIDED]) | P2 |
| F# Interactive integration | Custom: `sharplsp/fsi` | Send selection to FSI, evaluate | P2 |
| File ordering awareness | Custom: `sharplsp/fileOrder` | Semantic file reorder suggestions | P1 |

## [SHARPLSP-PERFORMANCE] Performance Requirements

| Metric | Target | Measurement Method |
|---|---|---|
| Cold start (first LSP response) | <3 seconds | Time from process launch to initialized response |
| Warm completion latency | <100ms (p50), <200ms (p95) | Time from keypress to completion list render |
| Hover latency | <150ms (p50), <300ms (p95) | Time from hover trigger to tooltip render |
| Go-to-definition latency | <100ms (p50), <250ms (p95) | Time from click/shortcut to navigation |
| Find references (1000-file solution) | <2 seconds | Time to enumerate all references |
| Diagnostic refresh on edit | <500ms | Time from keystroke to updated squiggles |
| Document symbol outline | <10ms | Time to render document symbol tree (tree-sitter) |
| Folding ranges | <5ms | Time to compute all folding ranges (tree-sitter) |
| Memory (medium solution, ~600K LOC) | <2GB Rust + <3GB sidecar | Resident set size under steady state |
| Memory (large solution, ~2M LOC) | <3GB Rust + <5GB sidecar | Resident set size under steady state |
| Incremental re-parse on keystroke | <1ms | tree-sitter incremental parse time |
| Sidecar crash recovery | <3 seconds | Time from crash detection to restored functionality |

### [PERF-PROGRESSIVE-LOAD] Progressive Background Solution Loading

Opening a solution MUST happen in the background and MUST NEVER freeze the editor UI or block unrelated requests while projects restore and evaluate (GitHub #563).

- **Non-blocking host request loop and explorer worker:** `sharplsp/workspaceSymbols`, `solution/read`, `project/compileItems`, compiler editor queries (`completion`, `inlayHint`, `semanticTokens`, `signatureHelp`), and sidecar `workspace/open` MUST NOT block the host's main LSP dispatch loop. `sharplsp/workspaceSymbols` is answered by ONE dedicated worker thread (`src/sharplsp/src/workspace_symbols/worker.rs`); requests queued behind a slow answer are coalesced so one walk per solution answers every waiting request. Syntax features (`textDocument/didChange`, folding, selection ranges, C# and F# syntax outlines) stay responsive immediately while compilers load.
- **Explorer read-ahead cache:** Before each compiler's `workspace/open`, the host reads the solution model (`solution/read`), each F# project's Compile items (`project/compileItems`), and all F# files' symbols (`textDocument/documentSymbols`, one batched request parsed in parallel) into the explorer cache (`src/sharplsp/src/explorer_cache.rs`). Entries are keyed by `paths::comparison_key` and stamped by file mtime and length (open buffers by content hash; projects by the project file plus every `Directory.Build.props`, `Directory.Build.targets`, and `Directory.Packages.props` above it). Choosing another solution empties the cache.
- **Load gate:** A compiler request that needs the semantic workspace MUST NOT overtake a scheduled `workspace/open` of the current selection; an open superseded by a newer selection never gates anything. The read-ahead is speculative background work: every request that would wait on the load preempts it first (cancelled with `$/cancelRequest`), so a held file read in the read-ahead never stalls a solution switch. The explorer then reads lazily. Load-free requests (`solution/read`, `project/compileItems`, `textDocument/documentSymbols`, configuration, `ping`) and host polling never preempt it.
- **Lazy Explorer listing:** A `sharplsp/workspaceSymbols` request with `lazy: true` MUST return project and folder nodes as soon as the solution model is available, including a request that arrived before the model was cached. F# Compile-item and symbol read-ahead can continue after the listing returns.
- **No wasted folder-root open:** When `csharp.solution_path` is configured or the client supplies `initializationOptions.solutionPath` (remembered workspace solution or sole root solution), both sidecars open that exact solution once on startup without globbing or restoring unrelated projects under the workspace root ([SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]). A subsequent `sharplsp/loadSolution` for the same solution does not re-run a redundant open.
- **Bounded concurrent restore and evaluation:** Independent projects restore concurrently (bounded 2–4 at once) and skip restore when their input digest matches ([DIAG-RESTORE]). F# design-time project evaluation is bounded (`SemaphoreSlim`, 2–4 concurrent evaluations) so large 100+ project solutions stay within strict RSS bounds.
- **Responsive hover while loading:** While a solution is loading, VS Code's hover middleware promptly returns a Markdown hover reading `Loading solution…` (with live phase/counts when available) for documents whose language sidecar has not yet emitted terminal `ready`/`failed`, instead of waiting behind `workspace/open`; once that language signals `ready`, normal semantic hover runs ([HOVER-ERRORS]).
- **Structured progress notifications (`sharplsp/loadProgress`):** Sidecars stream per-project load steps to the host, and the host forwards them to clients via the `sharplsp/loadProgress` LSP notification:

```json
{
  "solutionPath": "/absolute/path/to/Solution.sln",
  "language": "csharp",
  "phase": "restoring",
  "project": "/absolute/path/to/Project.csproj",
  "done": 1,
  "total": 10
}
```

| Field | Type | Meaning |
|---|---|---|
| `solutionPath` | `string` | Target of the `workspace/open` that produced the step (stamped by the sidecar from the open payload, index 4 in the positional MessagePack array defined by [the typeDiagram model](../../src/models/load-progress.td)). May be a project, folder, or file for lazy/single-file opens. Clients MUST ignore steps whose `solutionPath` does not match their current solution, using each tier's centralized path module ([SHARPLSP-ARCHITECTURE-PATHS]). |
| `language` | `"csharp" \| "fsharp"` | Compiler sidecar reporting progress; mixed solutions aggregate `done` and `total` across active languages |
| `phase` | `"restoring" \| "loaded" \| "ready" \| "failed"` (`"loading"` reserved) | Per-project events are `"restoring"` (completed restore attempts), `"failed"` (unavailable after restore; [DIAG-RESTORE]) or `"loaded"` (loaded projects, counting a multi-targeting project once). A project-scoped `"failed"` leaves the language active. A language-level `"ready"` or `"failed"` ends the load. |
| `project` | `string?` | Absolute project path for per-project events. Omitted on terminal language events. |
| `done` | `number?` | Completed project count for a per-project event. Omitted on terminal language events. |
| `total` | `number?` | Total project count for the current step. Restore totals include references. Omitted on terminal language events. |
| `message` | `string?` | Reserved, not sent by host/sidecars today (clients may display it if present on future `"failed"` events) |

Sidecars flush project notifications before answering `workspace/open`. The host enqueues each step as it decodes the IPC frame. It enqueues the terminal event on the same per-language queue after the open and buffer replay. This preserves step order without making the IPC reader wait for the editor. Every started language load MUST conclude with a language-level `"ready"` or `"failed"` notification so progress bars and project spinners settle. Clients ignore notifications and Explorer replies belonging to a superseded solution. See [SE-LOADING-FEEDBACK] for the editor behavior.

**Tests:** `src/sharplsp/tests/e2e_modules/progressive_load.rs`, `src/sharplsp/src/load_progress_tests.rs`, `src/sidecars/SharpLsp.Sidecar.Common.Tests/LoadProgressEndToEndTests.cs`, and `src/editors/vscode/src/test/suite/progressive-solution-load.test.ts`.

#### Formal verification `[PERF-PROGRESSIVE-LOAD-PROOFS]`

`make _proofs` (CI / Analyse, job "Formal verification") checks every guarantee below; a change that breaks one fails CI.

| Guarantee | Proof |
|---|---|
| The read-ahead pending count equals announces minus settles for every interleaving, never underflows, keeps one entry per solution and none at zero | Kani, `src/load-state/src/pending_proofs.rs` |
| Every queued explorer request is answered exactly once, by its own ask's walk, in arrival order | Kani, `src/load-state/src/coalesce_proofs.rs` |
| A cached explorer answer is served only while its input exists with the stamp it was computed from | Kani, `src/load-state/src/fresh.rs` |

Kani verifies the production functions themselves, in the dependency-free crate `sharplsp-load-state` (the host runs the same code), written against its `Table` trait so the proofs need no heap model. Nothing else in progressive load is formally verified. `src/proofs` still holds Lean models of the host, sidecar and editor state machines that once stood in this table (`LoadProgressOrdering`, `SolutionSelection`, `ExplorerReadAhead`, `RestoreFailureClosure`, `MemoryBounds`, `BuildSettling`, `TestDiscoveryBackoff`, `ProgressiveExplorer`). Each was typed by hand from the code and no test replays it on the code, so a theorem there says nothing about what ships. The tests above are the evidence for that behaviour.

## [SHARPLSP-PLAN] Implementation Plan

### [SHARPLSP-PLAN-PROTOCOL] Protocol Skeleton and Syntax Features

**Schedule:** Months 1–3.

- Rust binary implementing [LSP 3.17](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/) lifecycle (initialize, initialized, shutdown, exit)
- Full document synchronization (open, change, close, save) with VFS
- [tree-sitter](https://tree-sitter.github.io/tree-sitter/) integration for C# (v0.23.1) and F# ([ionide grammar](https://github.com/ionide/tree-sitter-fsharp))
- Document symbols, folding ranges, selection ranges, linked editing ranges from tree-sitter
- Basic syntax highlighting via tree-sitter queries
- VS Code extension that spawns the Rust binary via stdio
- CI/CD pipeline with cross-platform builds (Linux, macOS, Windows)
- Logging infrastructure via [tracing](https://crates.io/crates/tracing) crate with [OpenTelemetry](https://opentelemetry.io/) export

### [SHARPLSP-PLAN-SEMANTICS] Sidecar Integration and Core Semantics

**Schedule:** Months 4–8.

- C# sidecar with MSBuildWorkspace, full project loading, design-time build evaluation
- F# sidecar with FSharpChecker and MSBuild design-time project cracking
- IPC protocol implementation (MessagePack over named pipes/UDS) with health monitoring
- Completions, hover, signature help for both C# and F#
- Go to definition, declaration, type definition, implementation for both languages
- Find all references, document highlights for both languages
- Compiler diagnostics (real-time squiggles) for both languages
- Rename symbol for every renameable C# and F# code element (see [RENAME-SPEC.md](RENAME-SPEC.md))
- Full semantic tokens (classification) for both languages
- [salsa](https://salsa-rs.github.io/salsa/) database for incremental caching of semantic results
- Request coalescing and cancellation

### [SHARPLSP-PLAN-REFACTORING] Code Actions and Refactoring

**Schedule:** Months 9–14.

- All Roslyn built-in CodeFixProviders exposed via LSP code actions
- All Roslyn built-in CodeRefactoringProviders exposed via LSP code actions
- [FSAC](https://github.com/fsharp/FsAutoComplete) code fixes and refactorings for F#
- Extract method, extract variable, inline, move type, rename file
- Generate constructor, equals/hashcode, interface implementation, overrides
- Inlay hints (type inference, parameter names) for both languages
- Call hierarchy and type hierarchy
- Code lens (reference count, implementation count)
- Decompiled source navigation via [ICSharpCode.Decompiler](https://github.com/icsharpcode/ILSpy)

### [SHARPLSP-PLAN-ECOSYSTEM] Advanced Features and Ecosystem

**Schedule:** Months 15–20.

- Solution-wide error analysis (SWEA equivalent)
- Test discovery and execution ([xUnit](https://xunit.net/), [NUnit](https://nunit.org/), [MSTest](https://learn.microsoft.com/en-us/dotnet/core/testing/unit-testing-mstest-intro), [Expecto](https://github.com/haf/expecto), [FsCheck](https://github.com/fscheck/FsCheck))
- [DAP](https://microsoft.github.io/debug-adapter-protocol/specification) integration for debugging — see [DEBUGGING-SPEC.md](./DEBUGGING-SPEC.md) (Phase 4: netcoredbg + DapRouter; Phase 5: SharpLsp Debug Sidecar with full vsdbg parity)
- Workspace management (solution opening, project graph, NuGet management)
- F#-specific features: signature files, pipeline hints, FSI integration, file ordering
- Source generator output viewing
- Third-party analyzer support (NuGet analyzers for C#, [FSharp.Analyzers.SDK](https://github.com/ionide/FSharp.Analyzers.SDK) for F#)
- Monorepo-only unused public C# and F# code element analyzers
- Multi-editor verification (Neovim, Helix, Zed, Emacs, Sublime)
- Hot reload support via [dotnet watch](https://learn.microsoft.com/en-us/dotnet/core/tools/dotnet-watch)
- Performance optimization pass (memory budgets, salsa query/input lifecycle, lazy loading)
- Custom Rider-class inspections beyond Roslyn's built-in set

### [SHARPLSP-PLAN-LEADERSHIP] Beyond Parity

**Schedule:** Month 21 onward.

- AI-assisted code actions (LLM-powered refactoring suggestions via [MCP](https://modelcontextprotocol.io/) or custom protocol)
- Cross-language navigation (C# ↔ F# within the same solution, via binary references initially, source-level eventually)
- Architecture analysis (dependency visualization, cyclic dependency detection, layer violation warnings)
- Performance profiling integration ([dotnet-trace](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/dotnet-trace), [dotnet-counters](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/dotnet-counters))
- Memory analysis integration ([dotnet-dump](https://learn.microsoft.com/en-us/dotnet/core/diagnostics/dotnet-dump))
- Database-aware analysis (SQL-in-string validation, [EF Core](https://learn.microsoft.com/en-us/ef/core/) migration awareness)
- Collaborative editing support (operational transform / CRDT)

## [SHARPLSP-RISKS] Risks and Mitigations

| Risk | Impact | Likelihood | Mitigation |
|---|---|---|---|
| Roslyn Features APIs are internal | High | High | Use reflection for internal APIs. Contribute upstream PRs to make critical APIs public. Monitor Roslyn releases for API surface changes. |
| MSBuild evaluation complexity | High | Certain | Leverage MSBuildWorkspace (proven by [OmniSharp](https://github.com/OmniSharp/omnisharp-roslyn)). Build comprehensive test suite against real-world `.sln` and `.slnx` files. Handle failure gracefully with partial project loading. |
| Memory pressure in large solutions | High | Medium | Implement per-project sidecar pooling. Enforce memory budgets through salsa query/input lifecycle. Consider separate sidecar instances per project in extreme cases. |
| F# tree-sitter grammar incomplete | Medium | Medium | Fall back to FCS for any syntax feature where tree-sitter produces incorrect results. Contribute upstream to improve the grammar. |
| Roslyn version coupling | Medium | Certain | Pin Roslyn version per SharpLsp release. Test against multiple Roslyn versions in CI. Abstract sidecar RPC to isolate version dependencies. |

## [SHARPLSP-LICENSING] Licensing

SharpLsp is MIT-licensed. All dependencies are compatible:

| Component | License | Restrictions |
|---|---|---|
| [Roslyn](https://github.com/dotnet/roslyn) (Microsoft.CodeAnalysis.*) | MIT | None. Explicitly permits third-party tooling. |
| [FSharp.Compiler.Service](https://github.com/dotnet/fsharp) | MIT | None. |
| [.NET Runtime](https://github.com/dotnet/runtime) | MIT + Patent Promise | Patent promise covers applications running on .NET Runtime. |
| [Fantomas](https://github.com/fsprojects/fantomas) | Apache-2.0 | None. |
| [ICSharpCode.Decompiler](https://github.com/icsharpcode/ILSpy) | MIT | None. |
| [tree-sitter](https://github.com/tree-sitter/tree-sitter) / grammars | MIT | None. |
| [salsa](https://github.com/salsa-rs/salsa) | Apache-2.0 / MIT | Dual-licensed. |
| SharpLsp itself | MIT | Open source. No proprietary components. |

**Critical:** SharpLsp must never incorporate code from C# Dev Kit's proprietary components (Solution Explorer, IntelliCode, test explorer). These are closed-source under Visual Studio licensing. All equivalent features must be reimplemented from publicly documented APIs and protocols.

## [SHARPLSP-TODO] Complete Feature List

Priorities: P0 = launch blocker, P1 = fast follow, P2 = parity, P3 = later.

### [SHARPLSP-TODO-INTELLIGENCE] Code Intelligence

| Feature | Priority | Phase |
| --- | --- | --- |
| Auto-completion with full semantic context | P0 | 2 |
| Completion with import suggestions | P0 | 2 |
| AI-powered completion ranking | P3 | 5 |
| Snippet completion | P0 | 2 |
| Override member completion | P1 | 3 |
| Postfix completion templates | P2 | 4 |
| Hover / Quick Info (see [HOVER-SPEC.md](HOVER-SPEC.md)) | P0 | 2 |
| Signature help / parameter info | P0 | 2 |
| Inlay hints — type inference | P1 | 3 |
| Inlay hints — parameter names | P1 | 3 |
| Inlay hints — lambda return types | P2 | 3 |
| Regex syntax highlighting in strings | P2 | 4 |
| Date/time format string validation | P3 | 5 |

### [SHARPLSP-TODO-NAVIGATION] Navigation

| Feature | Priority | Phase |
| --- | --- | --- |
| Go to definition | P0 | 2 |
| Go to declaration | P0 | 2 |
| Go to type definition | P0 | 2 |
| Go to implementation | P0 | 2 |
| Go to base member | P1 | 3 |
| Find all references | P0 | 2 |
| Find usages (advanced, grouped) | P1 | 3 |
| Workspace symbol search | P0 | 2 |
| Document symbol outline | P0 | 1 |
| Call hierarchy (incoming) | P1 | 3 |
| Call hierarchy (outgoing) | P1 | 3 |
| Type hierarchy (supertypes) | P1 | 3 |
| Type hierarchy (subtypes) | P1 | 3 |
| Navigate to decompiled source | P1 | 3 |
| Navigate to source generator output | P2 | 4 |
| Navigate to metadata as source | P1 | 3 |
| Go to related files | P2 | 4 |
| Breadcrumb / scope bar | P1 | 3 |
| Structural navigation (next/prev member) | P2 | 4 |

### [SHARPLSP-TODO-DIAGNOSTICS] Diagnostics and Analysis

[DIAGNOSTICS-SPEC.md](DIAGNOSTICS-SPEC.md) defines default-enabled P0 solution-wide analysis. SharpLsp-owned monorepo analyzers are specified in [DIAGNOSTICS-STATIC-ANALYZERS-SPEC.md](DIAGNOSTICS-STATIC-ANALYZERS-SPEC.md).

### [SHARPLSP-TODO-REFACTORING] Code Actions and Refactoring

| Feature | Priority | Phase |
| --- | --- | --- |
| All Roslyn built-in code fixes | P0 | 3 |
| All Roslyn built-in refactorings | P0 | 3 |
| Extract method | P0 | 3 |
| Extract variable / constant / field | P0 | 3 |
| Extract interface | P1 | 3 |
| Extract superclass | P2 | 4 |
| Inline variable / method / constant | P1 | 3 |
| Rename symbol (all code elements and references) | P0 | 2 |
| Rename file to match type | P1 | 3 |
| Move type to file | P1 | 3 |
| Move nested type out of its container | P1 | 3 |
| Move type to namespace | P2 | 4 |
| Safe delete | P2 | 4 |
| Change signature | P2 | 4 |
| Introduce parameter | P2 | 4 |
| Generate constructor | P0 | 3 |
| Generate equals / GetHashCode | P1 | 3 |
| Generate interface implementation | P0 | 3 |
| Generate overrides | P1 | 3 |
| Generate property from field | P1 | 3 |
| Add using / open directive | P0 | 3 |
| Organize usings / opens | P0 | 3 |
| Convert between expression forms | P1 | 3 |
| Surround with (try, if, using, etc.) | P1 | 3 |
| Convert to LINQ / from LINQ | P2 | 4 |
| Convert string concatenation ↔ interpolation | P1 | 3 |
| Convert var ↔ explicit type | P1 | 3 |
| Invert if | P1 | 3 |
| Convert method group ↔ lambda | P1 | 3 |
| Pull members up / push members down | P2 | 4 |
| Convert class to record (C#) | P2 | 4 |
| Convert anonymous type to class/record | P2 | 4 |
| F#: Generate match cases from DU | P1 | 3 |
| F#: Generate record field stubs | P1 | 3 |
| F#: Convert pipe ↔ nested function calls | P1 | 4 |
| F#: Convert to/from computation expression | P2 | 4 |

### [SHARPLSP-TODO-FORMATTING] Formatting and Style

SharpLsp does **not** provide formatting. Use [CSharpier](https://csharpier.com/) for C# and [Fantomas](https://github.com/fsprojects/fantomas) (via [Ionide](https://ionide.io/)) for F#.

### [SHARPLSP-TODO-HIGHLIGHTING] Semantic Highlighting and Visual Features

| Feature | Priority | Phase |
| --- | --- | --- |
| Full semantic tokens | P0 | 2 |
| Delta semantic tokens | P1 | 3 |
| Folding ranges (tree-sitter) | P0 | 1 |
| Selection ranges (tree-sitter) | P0 | 1 |
| Linked editing ranges | P1 | 1 |
| Color information (CSS in Razor) | P3 | 5 |

### [SHARPLSP-TODO-DEBUGGING] Debugging and Testing

> Full debugging feature parity details: [DEBUGGING-SPEC.md](./DEBUGGING-SPEC.md)

| Feature | Priority | Phase |
| --- | --- | --- |
| Launch/attach .NET process | P1 | 4 |
| Breakpoints (line, conditional, logpoint) | P1 | 4 |
| Step in/out/over | P1 | 4 |
| Variable inspection | P1 | 4 |
| Watch expressions | P2 | 4 |
| Call stack navigation | P1 | 4 |
| Async logical call stack | P1 | 4 |
| Exception breakpoints | P2 | 4 |
| Data breakpoints | P2 | 5 |
| Return value display | P2 | 5 |
| Hot reload (method body edits) | P2 | 4 |
| Full expression eval (LINQ, lambdas) | P1 | 5 |
| Remote debugging (SSH) | P2 | 5 |
| Multi-process / compound launch | P2 | 4 |
| Test discovery (xUnit/NUnit/MSTest) | P1 | 4 |
| Test discovery (Expecto/FsCheck) | P1 | 4 |
| Run/debug individual test | P1 | 4 |
| Test result inline display | P2 | 4 |
| Continuous testing | P3 | 5 |
| Code coverage overlay | P3 | 5 |

### [SHARPLSP-TODO-WORKSPACE] Workspace and Project Management

| Feature | Priority | Phase |
| --- | --- | --- |
| Solution/project loading | P0 | 2 |
| SDK-style project support | P0 | 2 |
| Legacy .csproj/.fsproj support | P1 | 3 |
| Multi-targeting support | P1 | 3 |
| Central Package Management | P1 | 3 |
| Project dependency visualization | P2 | 4 |
| NuGet package search & install | P2 | 4 |
| NuGet package update suggestions | P2 | 4 |
| Add/remove project reference | P2 | 4 |
| File watching & auto-reload | P0 | 2 |
| Configuration via sharplsp.toml | P0 | 1 |
| Bundled required sidecars in VSIX | P0 | 1 |

### [SHARPLSP-TODO-FSHARP] F#-Specific Features

| Feature | Priority | Phase |
| --- | --- | --- |
| Pipeline type hints | P1 | 3 |
| Signature file generation (.fsi) | P1 | 4 |
| Union case generation | P1 | 3 |
| Record stub generation | P1 | 3 |
| Computation expression completions | P1 | 3 |
| Type provider navigation | P2 | 4 |
| F# Interactive (FSI) integration | P2 | 4 |
| File ordering awareness & reorder | P1 | 4 |
| Open statement management | P0 | 3 |
| Fantomas integration | P0 | 3 |
| FSharpLint integration | P1 | 4 |
| FSharp.Analyzers.SDK support | P1 | 4 |

### [SHARPLSP-TODO-DIFFERENTIATORS] Differentiating Features

| Feature | Priority | Phase |
| --- | --- | --- |
| Unified C# + F# in one LSP server | P0 | 2 |
| True editor-agnostic (10+ editors) | P0 | 1 |
| Cross-language go-to-definition (C#↔F#) | P2 | 4 |
| Cross-language find references (C#↔F#) | P2 | 4 |
| Zero-config, zero-license instant setup | P0 | 1 |
| Sub-millisecond syntax features (Rust+TS) | P0 | 1 |
| Architecture analysis & visualization | P3 | 5 |
| AI-assisted code actions via MCP | P3 | 5 |
| Database-aware string analysis (SQL) | P3 | 5 |
| Open governance & community-driven | P0 | 1 |


## [SHARPLSP-SUCCESS] Success Metrics

| Milestone | Criteria | Target Date |
|---|---|---|
| Alpha | Completions + diagnostics + go-to-definition working in VS Code for both C# and F# on a real-world solution | Month 8 |
| Beta | All P0 and P1 features working. Usable as a daily driver for C# and F# development | Month 14 |
| 1.0 Release | All P0, P1, P2 features. Performance targets met. 5+ editors verified | Month 20 |
| Community adoption | 1,000+ GitHub stars, 100+ daily active users | Month 24 |
| Feature leadership | Features no other tool has (cross-language nav, AI actions, architecture analysis) | Month 24+ |

## [SHARPLSP-DISTRIBUTION] Distribution

Per-platform VSIX paths and binary resolution are specified by [SHARPLSP-ARCHITECTURE-BINARIES] and [SHARPLSP-ARCHITECTURE-EXTENSIONS]. [DISTRIBUTION-SPEC.md](DISTRIBUTION-SPEC.md) is normative for version invariants, packaging, release workflow, and editor activation.

Under `[DIST-RUNTIME-ACQUIRE]`, the VS Code extension declares `ms-dotnettools.vscode-dotnet-runtime` as an `extensionDependencies` entry and calls `dotnet.acquire` for a per-user .NET 10 runtime. Acquisition MUST show non-interactive progress and a status-bar indicator.
