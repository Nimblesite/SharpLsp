# [DIAG-SPEC] Diagnostics Specification

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, must have its assertions, input permutations and tied proofs before it goes in. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

SharpLsp MUST surface compiler errors, warnings, and analyzer diagnostics across the solution without reporting stale compilation state.

## [DIAG-ARCHITECTURE] Architecture

SharpLsp uses LSP 3.17 pull diagnostics: the Rust host answers editor pulls through Roslyn/FCS sidecars, and sidecar workspace changes trigger `workspace/diagnostic/refresh`.

Implementations: [diagnostics.rs](../../src/sharplsp/src/diagnostics.rs), [pull_diagnostics.rs](../../src/sharplsp/src/pull_diagnostics.rs), and the [full-stack diagnostics tests](../../src/sharplsp/tests/e2e_modules/diagnostics_full_stack.rs).

### [DIAG-ARCHITECTURE-PULL-REFRESH] Pull and Refresh Cycle

SharpLsp MUST NOT push errors during workspace load while NuGet restore, source generators, or cross-project `CompilationReference` resolution is incomplete; doing so can produce phantom CS0246/CS0234 errors.

Instead:

1. **Workspace open**: Rust host opens the workspace in the sidecar. Sidecar runs [DIAG-RESTORE] before creating `MSBuildWorkspace`. Once the workspace is created, the sidecar subscribes to `Workspace.RegisterWorkspaceChangedHandler` and seeds a monotonic `global_state_version: u64`.
2. **Server advertises pull**: capabilities include `diagnosticProvider.workspaceDiagnostics: true` and `interFileDependencies: true`.
3. **Editor pulls**: editor sends `textDocument/diagnostic` (per file) and/or `workspace/diagnostic` (whole workspace) on its own schedule. A request may carry the opaque `previousResultId` returned earlier; the SharpLsp extension MUST NOT retain diagnostic results.
4. **Host queries salsa**: the Rust host evaluates the per-document diagnostic salsa query. On a memoized hit it reuses the query value; on a miss it asks the sidecar to call `Project.GetCompilationAsync().GetSemanticModel(tree).GetDiagnostics()` and `CompilationWithAnalyzers` for only the requested document, then supplies the result to salsa.
5. **Result identity**: response carries `resultId = "{project_version}:{doc_version}:{global_state_version}"`. If `previousResultId` matches the current salsa query identity, the host returns `DiagnosticReport.Unchanged` and skips IPC and semantic analysis.
6. **Refresh on change**: any sidecar-side `WorkspaceChanged` event (`ProjectAdded`, `ProjectReloaded`, `SolutionChanged`, `DocumentChanged`, restore completion) bumps `global_state_version` and emits `diagnostics/refresh`. The Rust host updates the corresponding salsa inputs, coalesces refreshes for 2000ms, and sends LSP `workspace/diagnostic/refresh`; the editor then re-pulls.

### [DIAG-ARCHITECTURE-SALSA] Salsa Ownership

Rust-host salsa is the only diagnostic memoization mechanism. Its inputs include document text and version, project version, `global_state_version`, and effective diagnostic configuration; its tracked query returns the per-document diagnostic report and result identity.

Shutdown releases the connection's session and clears its mode and in-flight load count. Until a later connection initializes a fresh session in the same host process, configuration lookup returns defaults; an active session cannot be silently replaced.

The extension and sidecars may retain protocol, UI, compiler-workspace, and process state, but MUST NOT retain diagnostic arrays, result lookups, compilation-result memoization, or other client-side/sidecar-local caches. A sidecar computes a document on a salsa miss and returns the value without storing a SharpLsp cache. Workspace and configuration changes update salsa inputs, and salsa dependency tracking performs invalidation; no LRU, map-backed memo table, or parallel ad-hoc cache is permitted.

### [DIAG-ARCHITECTURE-EAGER-SCAN] No Eager Solution Scan

The server MUST NOT scan `Solution.Projects` eagerly with `GetCompilationAsync()` during load: consumer projects can compile before dependency `CompilationReference`s are ready, and source generators or restore can still be incomplete. It also MUST NOT simulate a verification pass by sending unchanged text through `textDocument/didChange`; `WithDocumentText` does not rebuild metadata references or generator state. Pull responses report the current snapshot, and a later `global_state_version` bump causes the editor to re-pull.

### [DIAG-PUSH-GATE] Push Convergence Guarantee

Editors without pull support receive `textDocument/publishDiagnostics` pushes triggered by `didOpen`/`didChange`. Because a push persists until replaced, the Rust host version-gates every push:

1. Each `didOpen`/`didChange`/`didClose` registers a monotonically increasing push generation for the document URI.
2. A completed sidecar fetch publishes only if its generation is still newest; older results are dropped.
3. A failed fetch for the newest generation is retried at 1s intervals for up to 120 attempts, until it publishes or a newer generation supersedes it. Dropping the fetch could leave the previous publication on screen indefinitely.
4. A *provisional* set is republished on the same 1s cadence until it settles. A set carrying the file-based restore-pending code ([SCRIPT-FILEBASED-REFERENCES-FALLBACK](SCRIPTING-FILEBASED-SPEC.md)) describes a tier-2 placeholder compilation that a background MSBuild restore is about to replace; nothing else would ever re-publish the corrected set, so the placeholder's phantom `CS0246`s would stay on screen for the life of the document. The provisional state is identified by its own diagnostic code, never by parsing message text.
5. Generations are never reused after `didClose`, preventing an old in-flight fetch from matching a new document generation.
6. A semantic response (completion, hover, navigation, …) for a document whose *latest publication* is provisional is not sent until the host has re-fetched and republished that document's diagnostics. A feature answer computed from the upgraded tier-1 compilation must never reach the editor before the corrected diagnostic set does: the sidecar transport serializes requests, so the convergence fetch runs strictly after the request that produced the answer, and the corrected publication therefore precedes any tier-1-revealing answer on the client stream. Syntax-only, pull-diagnostic, and workspace-scoped requests are exempt — they cannot reveal the upgrade. The sidecar in turn captures a document snapshot and its tier-2 notice atomically (under its solution mutation lock), so a fetched set can never pair a pre-upgrade compilation with a post-upgrade "settled" notice state.

7. A push persists until replaced, so a document the compiler no longer lists is replaced with an empty publication and its generation retired. Every solution-wide push (after a load, a solution switch or a watched-file reload) first clears each published document its compiler stopped listing: a deleted source, a source dropped from its project, a folder of sources or a whole project folder moved out of the workspace. A document an editor holds open is left alone: it answers for itself and is cleared when it closes. A document that stays listed is never cleared, only published again. A compiler lists only what the workspace holds now: when a folder is opened again after its last project left, the compiler lets go of the solution it held (the C# compiler its MSBuild workspace, the F# compiler its project graph), so nothing of it is listed or answered; a folder that never had a project keeps the loose apps opened in it.

The last publication for a document MUST reflect its newest known text, and a document that left the workspace MUST end with an empty one.

### [DIAG-ARCHITECTURE-SCOPE] Analysis Scope

| Mode | Scope | Default | Use Case |
|------|-------|---------|----------|
| **Solution-wide (pull)** | Editor pulls `workspace/diagnostic`; sidecar answers per project on demand | **Enabled** | Full error visibility without opening files |
| **Open files only** | Editor only pulls `textDocument/diagnostic` for documents it has opened | Optional | Editors that don't issue `workspace/diagnostic` |
| **Per-project filter** | `workspace/diagnostic` partial-result handler restricts to filtered projects | Optional | Focus analysis on active development targets |

Solution-wide analysis is the default. The VS Code extension explicitly drives the workspace pull and renders results in the Problems panel before files are opened.

Native input subscriptions follow actual compiler source and project metadata, including adopted projects and linked sources outside the selected solution directory. Directory identity and containment use the host's canonical path module. One subscription covers its descendants; unchanged subscriptions survive scope updates, and obsolete subscriptions are removed when the compiler scope changes.

The shared project XML reader permits concurrent editor writes and atomic file replacement on Windows. Each completed save supplies current sources, flags, framework declarations, references and assembly identity. I/O and XML parse failures remain explicit results for the owning workspace's existing recovery boundary; a metadata read must not prevent an editor save ([DIAG-LSP-REFRESH], [#489](https://github.com/Nimblesite/SharpLsp/issues/489)).

Native watchers may combine source creation and modification into one event. The host compares touched SDK source identities with current compiler metadata once per event batch; an unknown source requires a project graph reload before diagnostics are returned. This must discover new implicit SDK sources and retire deleted sources without an editor file notification, while preserving unsaved overlays.

Source events under SDK `bin` or `obj` output directories MUST NOT adopt generated files as independent compiler inputs or abort later genuine source updates in the same batch. Native watchers and editor watched-file notifications share this path rule, including script sources. Compiler-owned generated diagnostics remain the engine's responsibility; project and restore-assets metadata invalidation remains enabled.

Compiler notifications refresh this input scope independently of the configured Problems visibility. A workspace pull establishes subscriptions before publishing its successful report. Subscription updates carry the captured input revision so an obsolete query cannot reattach an earlier workspace's roots. Compiler metadata requests run without holding the session lock; watch ownership retains input paths and tasks, while diagnostic result reuse remains exclusively in Salsa.

Native watcher rescan flags and observation errors across all active watch scopes coalesce over one 150 ms quiet window into a single rescan check. Only when that check confirms a compiler's inputs changed on disk does the host supersede in-flight work, invalidate the semantic memo and diagnostic store, reload the concerned compiler(s) while preserving unsaved overlays, and trigger the standard refresh. An idle rescan leaves in-flight requests running and keeps the semantic memo warm. Repaired closed-file errors must disappear and subsequent compiler errors must appear without restarting the host or either compiler. Observation loss and triggering inputs are logged with structured fields, never file contents ([DIAG-LSP-REFRESH], [#490](https://github.com/Nimblesite/SharpLsp/issues/490), [#694](https://github.com/Nimblesite/SharpLsp/issues/694)).

A rescan reloads a compiler only when something it opened or loaded changed on disk after its last open. For a folder workspace, each open records the set of project and solution files beneath it (skipping build output, VCS metadata, and JS packages), so a project of that compiler's language created, edited, or removed anywhere beneath the folder — including inside an already-existing subdirectory when the compiler previously loaded nothing — reloads it; projects of the other language and build churn never do; and a compiler that opened no workspace never reloads. A source created beside a loaded file, or anywhere in a directory created or changed beside one, reloads the compiler that loaded that file: an SDK-style project compiles it with no project edit; a new directory holding no source, and build output, reload nothing ([DIAG-LSP-REFRESH], [#153](https://github.com/Nimblesite/SharpLsp/issues/153), [#694](https://github.com/Nimblesite/SharpLsp/issues/694)).

## [DIAG-CONFIG] Configuration

```toml
# sharplsp.toml
[diagnostics]
# Run Roslyn/FCS analyzers (not just compiler diagnostics)
analyzers_enabled = true

# Answer workspace/diagnostic pulls for the whole solution (default: true).
# When false, the server returns no items for workspace pulls — only
# textDocument/diagnostic pulls (per open file) are answered.
solution_wide_analysis = true

# Filter which projects are returned by workspace/diagnostic pulls
# (glob patterns, empty = all). Per-file pulls are unaffected.
project_filter = []

# Severity threshold — drop diagnostics below this level before returning
# them to the editor. Values: "error", "warning", "info", "hint"
min_severity = "hint"

# Maximum diagnostics per file (0 = unlimited). Applied after severity filtering.
max_per_file = 0

# SharpLsp-owned static analyzers are configured under
# [diagnostics.static_analyzers]. Monorepo-only analyzers also require
# [workspace].repository_kind = "monorepo".

# Refresh debounce in milliseconds. Workspace mutations within this window
# coalesce into one workspace/diagnostic/refresh notification. Default 2000
# matches Microsoft.CodeAnalysis.LanguageServer.
refresh_debounce_ms = 2000

# Run `dotnet restore` on workspace open if project.assets.json is stale.
# Disabling this WILL produce phantom CS0246 for NuGet types until the
# user runs restore manually. Default true.
auto_restore_on_open = true
```

### [DIAG-CONFIG-PROJECT-FILTER] Project Filter

The `project_filter` field accepts glob patterns matched against project names or relative paths:

```toml
[diagnostics]
# Only return diagnostics for these projects in workspace pulls
project_filter = ["MyApp.Core", "MyApp.Api", "MyApp.Tests.*"]
```

When empty (default), every project in the solution is included. Per-document pulls (`textDocument/diagnostic`) are never filtered — the editor asked for that file specifically, so the server always answers.

### [DIAG-CONFIG-OWNED-SOURCES] Workspace Diagnostics Cover the Developer's Sources

Workspace-wide diagnostics report files a developer owns. Two kinds of file a workspace holds are nobody's to fix, and neither gets a workspace report, not even an empty one:

- **Build output.** A source file under a directory named `obj` or `bin` — the SDK's `obj/…AssemblyInfo.fs`, a pinned or generated source a project compiles from `obj/` — is compiled with its project but is never listed for workspace diagnostics, in either engine. The one test is each tier's path module (`NativePaths.IsBuildOutput`).
- **Gitignored projects.** Folder discovery ([SHARPLSP-ARCHITECTURE-PROJECTS-DISCOVERY]) leaves out every project and solution file git ignores, asked of git itself (`git check-ignore`), so a gitignored clone or scratch folder loads no project and reports nothing. A nested clone is ignored by the repository around it like any other ignored folder. Without git, outside a repository, or when git does not answer within its budget, nothing is treated as ignored.

Neither rule hides a file from its owner's eyes: a file opened in the editor answers `textDocument/diagnostic` as any document does, and a folder that is itself gitignored, opened on purpose as the workspace, keeps all its projects.

### [DIAG-CONFIG-RELOAD] Runtime Reconfiguration

Diagnostics settings are hot-reloadable via `workspace/didChangeConfiguration`. Changing `solution_wide_analysis`, `project_filter`, or `min_severity` bumps `global_state_version` and triggers `workspace/diagnostic/refresh` so the editor re-pulls under the new policy.

Static analyzer configuration and its monorepo-only gate are specified by [ANALYZERS-MONOREPO-GATE](DIAGNOSTICS-STATIC-ANALYZERS-SPEC.md#analyzers-monorepo-gate-monorepo-gate).

## [DIAG-CATEGORIES] Diagnostic Categories

### [DIAG-CATEGORIES-COMPILER] Compiler Diagnostics

| Source | C# (Roslyn) | F# (FCS) |
|--------|------------|----------|
| Syntax errors | `CS1001`, `CS1002`, ... | `FS0001`, ... |
| Type errors | `CS0029`, `CS0266`, ... | `FS0001`, ... |
| Missing references | `CS0246`, `CS0103`, ... | `FS0039`, ... |
| Nullable warnings | `CS8600`–`CS8798` | N/A (F# uses `option`) |

Compiler errors without a user-source location belong to the owning project and appear once at its project URI with a zero-length range at line zero. Source diagnostics keep their actual source owner. Generated-source edit hints such as unused imports do not become project-level Problems entries; compiler errors and warnings remain eligible.

Restored F# projects obtain their compile items, defines and reference assemblies from the SDK design-time command line, including single-target projects. The sidecar runtime's available APIs cannot determine whether a project's source is valid for its target framework. A separately built `netstandard2.1` source that uses `System.Threading.Lock` must report FS0039; switching back to `net10.0` retires only that error while preserving unrelated compiler findings ([#487](https://github.com/Nimblesite/SharpLsp/issues/487)).

### [DIAG-CATEGORIES-ANALYZER] Analyzer Diagnostics

| Source | API | Examples |
|--------|-----|----------|
| Built-in Roslyn analyzers | `DiagnosticAnalyzer` framework | IDE0001–IDE0090, CA1000–CA2000 |
| .editorconfig rules | `.editorconfig` → analyzer severity | Code style enforcement |
| Third-party NuGet analyzers | NuGet `<Analyzer>` references | StyleCop, SonarAnalyzer, etc. |
| FSharpLint | Current per-file FCS parse/type-check result | FL0065 hints, FL0071 complexity |
| FSharp.Analyzers.SDK | Plugin-based analyzers | Community F# analyzers |
| SharpLsp static analyzers | Solution-wide symbol/reference index | Monorepo-only unused public C#/F# code elements |

Monorepo-only unused-public-code behavior is specified by [ANALYZERS-UNUSED-PUBLIC](DIAGNOSTICS-STATIC-ANALYZERS-SPEC.md#analyzers-unused-public-unused-public-code-elements).

IDE code-style analyzers run in the editor under the effective `.editorconfig` whether or not the project sets `EnforceCodeStyleInBuild`, which governs the build alone. An IDE rule is reported once promoted to a warning or error; its hidden or suggestion default is not, so defaults never flood the report. `NoWarn`, an `.editorconfig` severity of `none`, pragma suppressions and `AnalysisMode` still win (#343).

An analyzer reference the sidecar cannot load — typically one built against a newer Roslyn than the sidecar hosts — is logged as a structured warning and reported as a project-level warning matching the SDK build: `CS9057` for a newer compiler, `CS8032` for an analyzer that cannot be created or loaded. A project never answers clean and empty while its analyzer references failed to load.

The same holds for a reference's source generators, including an assembly that holds generators and no analyzer: Roslyn reports a failed load once, and the workspace loads generators for a project's first compilation, so the sidecar asks each reference for its generators itself. When a generator needs a newer compiler than the sidecar hosts, the code it writes is missing from the compilation while the command-line build, with its own compiler, has it. The compiler then cannot know whether a partial member has its implementation part, so `CS8795` (method), `CS9248` (property) and `CS9275` (constructor, event) are withheld for that project: a project that builds cleanly never shows an error on every `[LibraryImport]`, `[GeneratedRegex]` or `[LoggerMessage]` member (#636), and its `CS9057` warning says the project is not told. Every other diagnostic stays. A generator that fails to load for a reason the build shares, such as a file that is no assembly, excuses nothing, and a project whose generators all loaded reports these errors as usual.

A finding whose rule has a documentation page carries it as LSP `codeDescription.href`: the C# descriptor's `HelpLinkUri` (compiler, IDE, CA and NuGet analyzers such as StyleCop alike) and FSharpLint's per-rule page. F# compiler codes carry none — their pages are not reliably published, and a dead link is worse than none. A link that is not a valid URI is dropped, never fatal.

FSharpLint uses the same current parse tree, checked file and source text as compiler diagnostics, including unsaved editor text. It preserves upstream rule identifiers, source ranges and inline suppressions. The nearest ancestor `fsharplint.json` applies independently of the process working directory; creating, changing or deleting it triggers diagnostic refresh for closed files. `analyzers_enabled = false` retires lint findings while preserving compiler diagnostics.

An invalid lint configuration or failed rule must not hide fresh compiler findings or masquerade as successful clean analysis. The source receives a warning `SLSPF0104` at zero-length range 0:0 while its current compiler diagnostics remain available. Repairing the configuration retires this warning and restores the actual lint findings. Cancellation remains cancellation. Stateful upstream rules are isolated between runs, including changed thresholds and interrupted analysis; a prior file or configuration must not create a false warning in the next run.

The compiler-compatible FSharpLint dependency is a normal source project reference, built from a revision-pinned upstream commit, fetched with git and verified by the SHA256 of its tar. Compatibility corrections use the real F# AST and reject unexpected source shapes. Unchanged builds retain prepared source and assembly timestamps; packaging includes upstream license and provenance. A developer-specific binary path must never be required.

Real source-builder CLI tests run against the compiled builder and pinned archive on both operating systems. They reject incorrect arguments, paths and archive bytes before extraction; verify both AST compatibility patterns and the rule-state correction; and preserve source, license, provenance and fingerprint timestamps on a verified no-op. Corrupt source or any fingerprint identity/hash field requires fresh extraction and verification. A matching output fingerprint never bypasses hashing the current archive. CI passes these inputs across [DIST-CI-ARTIFACT-TESTS] rather than recompiling the builder in the tooling consumer.

**What the report shows, a fix can act on.** Code actions resolve fixes against the same analyzer diagnostics the document report shows — the same analyzers under the same .editorconfig filter, computed once per document snapshot — so a rule promoted to a warning or error (IDE0001 *name can be simplified*, IDE0002, any other) never appears without the code fix Roslyn ships for it ([REFACTOR-NEVER-SILENT]). The four style rules offered as rewrites (IDE0007, IDE0008, IDE0160, IDE0161) are also offered at their default severity.

### [DIAG-CATEGORIES-TAGS] Unnecessary and Deprecated Tags

A finding on unused or unreachable code carries LSP `DiagnosticTag.Unnecessary` (1), so the editor greys the code out. A finding on a use of an obsolete symbol carries `DiagnosticTag.Deprecated` (2), so the editor strikes it through. Every other finding carries no tag, and the host then sends no `tags`.

| Language | `Unnecessary` | `Deprecated` |
|---|---|---|
| C# | Every finding whose rule's descriptor carries Roslyn's `WellKnownDiagnosticTags.Unnecessary` custom tag (`IDE0005`, `IDE0051`, …; the compiler's `CS8019` carries none, and `IDE0005` greys the same using out), and SharpLsp's dead code `SLSPC0101` | `CS0612`, `CS0618`, `CS0619` |
| F# | SharpLsp's dead code `SLSPF0101`, unused `open` `SLSPF0102` and redundant qualifier `SLSPF0103`; FCS's unused value `FS1182` and never-matched rule `FS0026` | `FS0044` |

Each sidecar sends the tags as LSP numbers on the diagnostic wire, after the help link; the host passes them through unchanged, push and pull alike.

### [DIAG-CATEGORIES-LIVE] Live Squiggles

Live diagnostics flow through [DIAG-ARCHITECTURE-PULL-REFRESH]:

- **On document change**: editor's pull-diagnostic client sends `textDocument/diagnostic` after its own debounce. Sidecar's `LspWorkspaceManager` change handler bumps `global_state_version`, host emits debounced `workspace/diagnostic/refresh`, editor re-pulls anything else that may have been affected by inter-file dependencies.
- **On project change**: sidecar's `Workspace.RegisterWorkspaceChangedHandler` fires for `ProjectReloaded` / `ProjectAdded`. Sidecar bumps `global_state_version` and signals `diagnostics/refresh`.
- **On workspace load**: NO eager analysis. After NuGet restore + workspace open complete, the sidecar fires `diagnostics/refresh` once. The editor pulls — that pull is the first diagnostic computation, and it is correct because restore has finished.

## [DIAG-LSP] LSP Protocol

### [DIAG-LSP-CAPABILITIES] Server Capabilities

```json
{
  "diagnosticProvider": {
    "interFileDependencies": true,
    "workspaceDiagnostics": true,
    "identifier": "sharplsp"
  }
}
```

`workspaceDiagnostics: true` is mandatory — it is how the editor knows it can ask SharpLsp for solution-wide errors. `identifier: "sharplsp"` lets the editor distinguish SharpLsp's diagnostics from other servers.

#### [DIAG-LSP-CAPABILITIES-EXCLUSIVE] One model per client

The push and pull models are **mutually exclusive per client**. A client offered both runs both: `vscode-languageclient` creates one `DiagnosticCollection` for `publishDiagnostics` and a second one for `textDocument/diagnostic`, and `vscode.languages.getDiagnostics` concatenates every collection, so each diagnostic is reported — and counted — twice.

Clients declaring `textDocument.diagnostic` MUST be offered `diagnosticProvider` and served exclusively through pull, even when they also declare `textDocument.publishDiagnostics`. Modern VS Code declares both capabilities; preferring push in that case prevents its workspace diagnostic client from running. Clients that support only publication use the generation-gated fallback in [DIAG-PUSH-GATE]. No pull client receives a second copy through publication.

### [DIAG-LSP-PULL] Pull Model (`textDocument/diagnostic`, `workspace/diagnostic`)

LSP 3.17 pull diagnostics is the primary model negotiated by modern clients ([DIAG-LSP-CAPABILITIES-EXCLUSIVE]). Both Roslyn and FCS contribute the current diagnostics of their loaded documents. Compiler or sidecar failures MUST produce a retriable request error; they MUST NOT become empty successful reports that falsely claim the source is clean.

Per-document request:

```jsonc
// → request
{
  "method": "textDocument/diagnostic",
  "params": {
    "textDocument": { "uri": "file:///path/to/File.cs" },
    "previousResultId": "p:42|d:7|g:118"  // optional, from a prior response
  }
}

// ← response (changed)
{
  "result": {
    "kind": "full",
    "resultId": "p:42|d:7|g:119",
    "items": [
      {
        "range": { "start": { "line": 10, "character": 4 }, "end": { "line": 10, "character": 20 } },
        "severity": 1,
        "code": "CS0029",
        "source": "sharplsp-csharp",
        "message": "Cannot implicitly convert type 'string' to 'int'"
      }
    ]
  }
}

// ← response (unchanged — server skipped recomputation)
{
  "result": { "kind": "unchanged", "resultId": "p:42|d:7|g:118" }
}
```

`resultId` format is `p:{project_version}|d:{doc_version}|g:{global_state_version}`. When `previousResultId` matches the current salsa query identity, the host returns `{ kind: "unchanged" }` (LSP 3.17 §10.6.1) and skips both IPC and semantic analysis.

Workspace request (`workspace/diagnostic`) is supported with partial-result streaming so large solutions don't block on a single response.

### [DIAG-LSP-REFRESH] Refresh Notifications (`workspace/diagnostic/refresh`)

When sidecar state changes update diagnostic salsa inputs, the host sends:

```json
{ "method": "workspace/diagnostic/refresh" }
```

This tells the editor that prior result identities are invalid and it must re-pull. The SharpLsp extension retains no diagnostic result data. Refreshes are debounced 2000ms, collapsing multiple workspace events within the window into one notification.

Refresh triggers (sidecar → host IPC notification `diagnostics/refresh` carrying the new `global_state_version`):

- `WorkspaceChangeKind.ProjectAdded`, `ProjectReloaded`, `ProjectRemoved`, `SolutionAdded`, `SolutionChanged`, `SolutionReloaded`
- NuGet restore completion
- Source generator output updated (`Compilation.WithReferences` / generator-driver state change)
- `.editorconfig`, `.globalconfig` and `fsharplint.json` changes, including inherited configuration above the selected solution
- Analyzer reference added/removed

Native subscriptions follow the selected solution and compiler-owned source/project directories. Ancestor directories are watched without recursion for inherited analyzer/build configuration only, NuGet configuration included. Creating, modifying or deleting inherited configuration refreshes closed-file findings; unrelated ancestor sources and sibling projects do not enter this input scope. A directory changing from an ancestor subscription to a compiler root must receive a recursive subscription.

A watched-file batch reloads only the compilers whose loaded graph it concerns: a project or solution file of the compiler's language that it loaded, or that its folder workspace discovers beneath it; inherited or imported configuration above one of its projects; a source added to or removed from one of its projects; and restore outputs of its projects (see below). What the compiler's latest open already ran with, or without, concerns it no more, so **one change reloads a compiler once**, however often a second watcher, a late event or a rescan announces it ([#743](https://github.com/Nimblesite/SharpLsp/issues/743)). A project or configuration file concerns it only if its content differs from what that open read (recorded once the open completes, for every configuration file beside or above a project whatever its name, and every project file beneath a folder workspace), it was written after the open began, or the open never read it: content, not a timestamp, decides, so a restored timestamp never hides an edit. A source the compiler loaded that still exists reloads nothing, since closed-file synchronization hands it the disk text. An editor reports a freshly written solution's files after it is opened, and reloading for them retired every code action the compiler had offered, so a quick fix resolved to no edit ([#660](https://github.com/Nimblesite/SharpLsp/issues/660)). A removed file concerns it only if that open read or loaded it, failed, or could have lost it while running; otherwise the open already ran without it. The open also records the sources inside its projects that it left out: saving one reloads nothing, and one that arrives, or could have arrived while the open ran, reloads once. A project no compiler loaded, such as a scratch project beside the selected solution, reloads none. A watched-file reload reopens, in each compiler, the workspace that compiler last opened, under the same per-compiler lock as every other open, so a reload never reopens a superseded selection and never hands one compiler the other's. It replays the open buffers the compiler's graph owned before the reload, so an owner adopted for an open file survives it while a document an explicit selection excluded stays excluded ([DIAG-TRUTH-RECOVERY]). SDK restore outputs (`project.assets.json` and the `.props`/`.targets` named after the project file or `*.nuget.g.*`, beneath `obj`) written before that compiler's latest completed open were consumed by that open's own restore and reload nothing; later ones, an external restore or their removal, reload the compiler without restoring again, since a restore would rewrite them and feed the next batch ([DIAG-RESTORE]). Any other project or configuration file beneath `obj` or `bin` was copied or unpacked by a build: it reloads nothing and never asks for a restore. The host logs at info level which input reloaded which compiler. Once a reload or a closed-file disk synchronization completes, the pull revision advances again: a pull that reached the compiler before the mutation memoized pre-change inputs and must not be answered `unchanged` afterwards.

### [DIAG-LSP-PUSH] Push Model (`textDocument/publishDiagnostics`)

Push exists only as a fallback for editors that do not advertise `textDocument.diagnostic.dynamicRegistration` (i.e. older LSP clients that predate 3.17 pull). When push is the only option, the host treats every refresh trigger as a per-document publish, reusing the same per-document analysis pipeline.

SharpLsp's VS Code extension always negotiates pull. Push fallback exists for editor coverage (some Vim plugins, older Eclipse JDT-LSP-style clients), not as the canonical path.

### [DIAG-LSP-SEVERITY] Severity Mapping

| Roslyn Severity | LSP DiagnosticSeverity |
|-----------------|----------------------|
| `Error` | 1 (Error) |
| `Warning` | 2 (Warning) |
| `Info` | 3 (Information) |
| `Hidden` | 4 (Hint) |

## [DIAG-IPC] Sidecar IPC Messages

### [DIAG-IPC-DOCUMENT-REQUEST] Request: `workspace/diagnostics`

Per-document pull. Called by the Rust host in response to LSP `textDocument/diagnostic`.

Payload (MessagePack):

```csharp
[MessagePackObject]
class DiagnosticsRequest
{
    [Key(0)] string FilePath;
    [Key(1)] string? PreviousResultId;   // reserved for wire compatibility; host sends null
}
```

The sidecar always returns `DiagnosticResult[]` and MUST NOT memoize results or decide `unchanged`. The Rust host's [DIAG-ARCHITECTURE-SALSA] query owns result reuse, assigns `ResultId`, and returns the LSP `Changed`/`Unchanged` report.

### [DIAG-IPC-DOCUMENT-RESPONSE] Response: `DiagnosticResult[]`

```csharp
[MessagePackObject]
class DiagnosticResult
{
    [Key(0)] string FilePath;
    [Key(1)] int StartLine;
    [Key(2)] int StartCharacter;
    [Key(3)] int EndLine;
    [Key(4)] int EndCharacter;
    [Key(5)] string Message;
    [Key(6)] string Severity;  // "Error", "Warning", "Info", "Hidden"
    [Key(7)] string Code;      // e.g. "CS0029", "IDE0001"
}
```

### [DIAG-IPC-WORKSPACE-PULL] Workspace Diagnostic Metadata

The Rust host calls `workspace/diagnostics/documents` to enumerate user-source identities and `workspace/diagnostics/projects` to enumerate project identities. Both return the same three-field `DiagnosticDocument` records (file path, project name, project path), without compiling or retaining diagnostic results. The source-only contract remains unchanged.

For each salsa miss, `workspace/diagnostics` computes a source document and `workspace/diagnostics/project` computes the requested project-level compiler findings. Both accept the native path and return `DiagnosticResult[]`. The host owns LSP workspace partials and result identities; stable salsa hits skip compiler IPC. A clean project needs no initial editor entry, while a previous project report receives an explicit empty result after repair.

The legacy `workspace/diagnostics/all` bulk RPC MUST NOT be restored; workspace-wide analysis happens lazily through per-document pulls as specified by [DIAG-ARCHITECTURE-EAGER-SCAN]. Both sidecars reject that method before payload deserialization. The protocol regression must use a valid bulk payload, then prove ordinary metadata/document requests and process liveness remain available. Tests that collect solution results enumerate actual source metadata and issue the same lazy document requests; they do not retain a separate production bulk scanner ([#484](https://github.com/Nimblesite/SharpLsp/issues/484)).

### [DIAG-IPC-REFRESH] Notification: `diagnostics/refresh`

Sidecar → host notification fired when an input changes and the host must update diagnostic salsa inputs. Payload:

```csharp
[MessagePackObject]
class RefreshNotification
{
    [Key(0)] ulong GlobalStateVersion;
    [Key(1)] string[] AffectedProjectIds;   // empty = whole workspace
}
```

The host coalesces refreshes via a 2000ms debounced batch and emits LSP `workspace/diagnostic/refresh`.

### [DIAG-IPC-INITIALIZED] Notification: `workspace/initializationComplete`

Sidecar → host notification fired exactly once after NuGet restore + `MSBuildWorkspace.OpenSolutionAsync` complete. The host forwards as the LSP custom notification `workspace/projectInitializationComplete` (matching `Microsoft.CodeAnalysis.LanguageServer`'s contract). Editors use this to dismiss "Loading projects…" UI.

## [DIAG-RESTORE] NuGet Restore Gate

Before workspace creation, SharpLsp applies this restore gate:

Explicit workspace opens honor `diagnostics.auto_restore_on_open`, enabled by default. The host sends that policy before `workspace/open`, including after process recovery. With opt-out, workspace opening leaves missing assets untouched. With opt-in, both compiler engines restore missing or older SDK assets before creating their compiler workspace. Live configuration applies to the next workspace open. Owning-file loads retain the language-specific contracts below.

1. Before calling `MSBuildWorkspace.OpenSolutionAsync`, the sidecar inspects each project's `obj/project.assets.json`.
2. If `assets.json` is missing, older than the `.csproj`, or its `PackageReference` set differs from the `.csproj`, the sidecar shells `dotnet restore <path>` via a `DotnetCliHelper` equivalent. Restore progress is reported via LSP `$/progress` (work-done token established at workspace open).
3. Only after restore completes does the sidecar create `MSBuildWorkspace`.
4. Restore completion bumps `global_state_version` and triggers an initial `diagnostics/refresh`.

The gate is mandatory because unresolved `<PackageReference>` items can produce CS0246/CS0234 diagnostics on the first pull.

When a solution or folder workspace (F# or C#) has a failed restore, including a timeout, SharpLsp reports that project and its transitive dependents as failed (per-project `loadProgress` `"failed"` and a project-file `SLSPF0001`/`SLSPC0001` error diagnostic on that project only) and opens the independently restored projects. Failed projects provide syntax features while their semantic workspace is unavailable. Restore failures remain in the sidecar log. Repairing the project and reopening the workspace restores its semantic features and clears the error. A single-project open — or a workspace where every root project fails — still fails the open as a whole. Propagation excludes exactly the projects reachable from failed restores through reverse project references.

Imported restore inputs participate even when the project file is unchanged. Static freshness inspection follows literal `.props`/`.targets` imports recursively, inherited `Directory.Build.props`, `Directory.Build.targets`, `Directory.Packages.props`, NuGet configuration and `global.json`, and the referenced project graph. Changed or missing inputs require SDK restore before compiler workspace creation. A deletion before the first proof in a sidecar process is out of scope for this in-memory check. Conditions, property/item expressions, globs, tasks and unrecognized SDKs require the SDK to evaluate the restore graph; SharpLsp must not interpret them with a second MSBuild evaluator. Repeated project references share inspection, and cyclic references defer to the SDK's failure instead of recursing indefinitely. This inspection retains no diagnostic result cache.

A graph the SDK must evaluate is restored once, not on every open ([PERF-PROGRESSIVE-LOAD], [#563](https://github.com/Nimblesite/SharpLsp/issues/563)). After a restore SharpLsp ran succeeds, it records a digest of the bytes of every file the graph is known to read (the project, its inherited configuration, its imports recursively, and the same for every project it references) together with the size and timestamp of the `project.assets.json` that restore left. An open whose digest matches skips the restore: the SDK already restored exactly these bytes into exactly this output. Nothing is evaluated: conditions and expressions inside those files are the SDK's, and only the set of files matters. The digest reads bytes, never timestamps, so a change that preserves a file's modification time still restores. An import path that starts with the reserved `$(MSBuildThisFileDirectory)` is literal, since MSBuild defines it as the importing file's directory and nothing can redefine it. A graph with any other evaluated or wildcard import path, a project reference added by an imported file, or a referenced project that is missing is unknown: it has no proof and is restored on every open, as before. The proof is one small file per project under the system temporary directory; losing it costs one restore. What the files cannot show, such as a changed environment variable or a newly installed SDK, needs a restore or build by the user, as it does for the static fast path.

An imported package version change must reveal its actual compiler error in unopened files, and an imported repair must retire only that error automatically. Existing unrelated compiler errors remain visible throughout. The project bytes and timestamp must remain untouched; a separately restored SDK build determines the expected package signature. Implements the release regression tracked in [#482](https://github.com/Nimblesite/SharpLsp/issues/482).

Preserving a project's modification time must not hide a changed or removed package reference. The static fast path compares literal declarations with every actual SDK framework dependency snapshot, including package identity and version. Unknown declarations, implicit or centrally supplied dependencies, and metadata that cannot be proven unchanged defer to SDK restore. Removing metadata such as `PrivateAssets` or `IncludeAssets` must also invalidate an older snapshot containing it. Equivalent nested `Version` declarations may retain the fast path; NuGet version normalization remains the SDK's responsibility. Real compiler/Problems regressions must exercise package signature changes and removals in both languages, then live repair, while the erroneous file stays closed and unrelated errors remain ([#485](https://github.com/Nimblesite/SharpLsp/issues/485)).

The declared `TargetFramework`/`TargetFrameworks` set must also match the SDK's `originalTargetFrameworks` snapshot even when the project timestamp is preserved. Switching, adding or removing a target requires restore; reordering the same literal set may reuse the actual SDK output. Multiple or unevaluated declarations defer to SDK evaluation rather than a second framework evaluator ([#486](https://github.com/Nimblesite/SharpLsp/issues/486)).

Restore exit code zero alone is insufficient proof that a project can load: SDK restore can permit unresolved imports. After a successful restore, normal SDK evaluation of the same project and global properties must succeed before SharpLsp reports restoration complete. Querying `TargetFramework` through `dotnet msbuild -getProperty` performs this evaluation without executing a build. Missing or malformed imported files return a failure, and repairing them permits recovery without rewriting the project ([#483](https://github.com/Nimblesite/SharpLsp/issues/483)).

Restore children resolve their own SDK: the host's in-process MSBuild registration variables are not inherited, so a workspace without a global.json restores against the SDK the CLI selects (the newest installed), never the host's pinned one. Each restore stage is bounded at two minutes; a stage that does not finish within the limit is stopped — its whole process tree killed — and reported as a failed restore naming the stage and the limit.

**F# owning projects.** Before an owning-file load ([SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-OWNING]), the F# sidecar restores the owner again (`dotnet msbuild -t:Restore`) when its `obj/project.assets.json` names a package that none of the assets file's package folders holds. Clearing the NuGet cache leaves a built project in exactly that state: MSBuild trusts the build's assets cache, so its design-time command line references none of the packages. The netstandard reference pack is one of them, and without its core library FCS aborts every check, so hover, completion and navigation answer nothing. A project that has never been restored is not restored by this owning-file gate. The log names the project, how many packages are gone and the first of them, then whether the restore succeeded.

**C# owning projects.** The C# sidecar never restores a project it loads only because the user opened one of its files ([SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING]). An owner with no `obj/project.assets.json` stays unloaded, and the edit reports `dotnet restore <owner>` as the remedy. Opening a file must leave the user's project exactly as it was.

## [DIAG-PERFORMANCE] Performance Targets

| Metric | Target |
|--------|--------|
| Per-document pull (salsa memoized) | <5ms (returns `unchanged`) |
| Per-document pull (cold) | <200ms p50, <500ms p95 |
| Workspace pull, partial result for first document | <500ms after restore completes |
| Workspace pull, full result for 50-project solution | <10s after restore completes |
| Refresh debounce window | 2000ms (matches Roslyn LSP) |
| NuGet restore (`assets.json` valid) | <100ms (gate skipped) |
| NuGet restore (cold) | bounded only by `dotnet restore` itself; surface via `$/progress` |
| Memory overhead (salsa diagnostic memoization) | <200MB additional for 50-project solution |

## [DIAG-SCOPE] Supported Scope

| Capability | Priority | Phase |
|------------|----------|-------|
| Compiler errors and warnings | P0 | Two |
| Roslyn analyzer diagnostics | P0 | Two |
| Solution-wide error analysis, default enabled | P0 | Two |
| Unused using/open detection | P0 | Two |
| Monorepo-only unused public code detection | P0 | Four |
| Nullable reference analysis | P1 | Three |
| `.editorconfig` code-style enforcement | P1 | Three |
| Third-party NuGet analyzers | P1 | Four |
| FSharp.Analyzers.SDK support | P1 | Four |
| Code metrics | P2 | Four |
| Value tracking and data flow | P2 | Four |
| IL inspection | P3 | Five |
| Heap allocation viewing | P3 | Five |

## [DIAG-ANALYSIS] Background Analysis Strategy

### [DIAG-ANALYSIS-PULL] Pull-Driven Analysis

There is no background scan thread. Roslyn analysis happens only when the editor pulls:

- **Lazy compilation**: on a salsa miss, the sidecar invokes `Project.GetCompilationAsync()` for the requested document's project and returns the resulting diagnostics without retaining a SharpLsp memo table.
- **Salsa query identity**: per [DIAG-LSP-PULL], repeat pulls for unchanged documents return `{ kind: "unchanged" }` from the Rust-host salsa query without re-running Roslyn. The tracked inputs include `global_state_version`, so workspace mutations invalidate affected query values.
- **Workspace event subscription**: the sidecar's `Workspace.RegisterWorkspaceChangedHandler` is the only active background work. It mutates `global_state_version` and emits `diagnostics/refresh`. It does not analyze anything itself.

### [DIAG-ANALYSIS-CANCELLATION] Cancellation

- F# references, implementations, incoming calls and subtypes carry the request token through file and project checks. Cancellation releases the request queue before obsolete source I/O finishes; the wire boundary rejects a cancelled result rather than returning empty success (#562). The host answers every call and type hierarchy request off its input loop, so a cancel or an edit reaches the compiler while it still works on one, and no other request waits behind it.
- The Rust host cancels in-flight per-document IPC requests when the editor sends a fresh pull for the same document with a higher `previousResultId`-implied version (or a different `previousResultId`).
- An editor open, change or close supersedes older diagnostics and CodeLens work for that document, plus older workspace scans, before foreground compiler IPC. This also applies when the next pull repeats the same `previousResultId`; a cached result identity does not identify the newest editor input. Unrelated document requests remain active.
- An explicit solution selection supersedes all older diagnostics and CodeLens work before foreground workspace loading. Acknowledging the selection cannot leave old compiler I/O blocking the new solution. New workspace pulls retire excluded reports explicitly, and switching back restores current compiler truth without restarting the host or compiler.
- The sidecar passes the IPC `CancellationToken` straight into `GetSemanticModelAsync` / `GetAnalyzerSemanticDiagnosticsAsync`.
- A `WorkspaceChanged` event mid-pull does not cancel the pull. The pull completes against its snapshot, returns its `resultId`, and the bumped `global_state_version` causes the next refresh to invalidate it. This matches `AbstractPullDiagnosticHandler`'s snapshot-isolation behavior in `dotnet/roslyn`.
- A compiler finishing the load of the selected workspace (`workspace/initializationComplete`, or the selected solution's open completing) is not a `WorkspaceChanged`: in-flight pulls enumerated that compiler's inputs while it loaded, so they never held the selection's projects. They are superseded and retried, and the first successful pull after a selection carries every loaded compiler's reports.

#### [DIAG-ANALYSIS-CANCELLATION-LOCK] The F# compiler's lock

FCS 43.12 takes a project's lock and only then enters the block that gives it back. A cancellation landing between the two keeps the lock, and every later check of that project waits for it forever. Every cancellable compiler call therefore goes through `FSharpCompilerCall.run`, which, once its call is cancelled, frees the lock of the project and of each project it reads in memory. A lock another call holds is waited for, never taken from it (#735).

### [DIAG-ANALYSIS-INCREMENTAL] Incremental Updates

When a file changes:

- The host updates its VFS, sends `textDocument/didChange` IPC to the sidecar (which calls `_solution.WithDocumentText(...)`), and the sidecar emits `diagnostics/refresh` carrying only the affected project's IDs in `AffectedProjectIds`.
- The host's debounced refresh queue collapses bursts; the LSP `workspace/diagnostic/refresh` notification fires once per debounce window.
- The editor re-pulls. Files whose salsa inputs did not change return `{ kind: "unchanged" }` because their `resultId` remains valid.

## [DIAG-HYGIENE-GUARD] The Repository's Own Diagnostics

SharpLsp is its own first user: opened on this repository, its Problems panel shows nothing but the fixtures that exist to demonstrate diagnostics. A guard keeps it so.

- **The guard.** `src/build/ci/workspace-diagnostics.mjs` starts the real host over stdio on a folder (this checkout by default), initializes as an editor does, waits for `workspace/projectInitializationComplete`, pulls `workspace/diagnostic` until two pulls agree with no refresh between them, and fails when any diagnostic of any severity lies outside the allow-list. `make _check-workspace-diagnostics` runs it; CI runs that in the Tooling job with the prebuilt host and sidecars, after a Debug build that gives every project the design-time references its compilers read.
- **The allow-list** is path parts, not codes: `/diagnostic-lint`, `/diagnostic-tags`, `/diagnostic-cancellation`, and `/test-fixtures/workspace/fsharp/CodeFixes.fs`, the file the code-fix suites remove an unused open and a redundant qualifier from. Nothing else may carry a diagnostic.
- **What keeps it at zero.** Build output and gitignored projects are never reported ([DIAG-CONFIG-OWNED-SOURCES]). The repository's `fsharplint.json` is FSharpLint's default configuration, which the linter requires in full, with one rule off: `ensureTailCallDiagnosticsInRecursiveFunctions` asks for `[<TailCall>]` on every `rec`, which a local function cannot carry and tree or task recursion cannot honour. The functions that are tail-recursive carry the attribute, and the F# projects turn on FS3569, so the compiler fails a build whose `[<TailCall>]` function is not. Six fixture lines whose names and positions tests assert suppress their one finding with a trailing `fsharplint:disable-line`, which moves no position; three synchronous bridges keep `Async.RunSynchronously` with the reason stated above them.
- **Fixing at the compilers' ranges.** `src/build/debug/fix-diagnostics.mjs` runs the same pull and repairs one code at a time without searching source text: `--code` edits each reported range (parenthesise a single-tuple list element, drop the qualifier Roslyn marks unnecessary), `--fix-all` applies the server's own *Fix all in solution* action, and `--rename` renames each identifier a naming rule reports through `textDocument/rename`. The clean-up from 4,460 diagnostics to zero was done with it, and found four product bugs on the way: quick fixes missing for promoted IDE rules ([DIAG-CATEGORIES-ANALYZER]), a class holding only a `[ModuleInitializer]` reported dead, an F# rename that accepted a name its module already declared ([RENAME-ERRORS]), and F# comments and strings escaping the tree-sitter pre-validation ([DEFINITION-PERFORMANCE]).

## [DIAG-TRUTH] Truth Guarantees

### [DIAG-TRUTH-GUARANTEES] Guarantees

- Solution-load completion invalidates diagnostics before clearing the loading state. Salsa invalidation runs off Tokio workers, and store mutations do not hold the diagnostics session lock across Salsa writes (#561).
- If `dotnet build` succeeds with zero errors against the same source, the next pull (after refresh debounce + restore completion) returns zero Error-severity diagnostics.
- A diagnostic in the Problems panel corresponds to a real Roslyn compiler or analyzer diagnostic from the current `Solution` snapshot.
- A workspace mutation that changes a file's diagnostics produces an LSP `workspace/diagnostic/refresh` within 2000ms (the debounce window). Editors converge to truth one pull cycle after that.
- A failed SDK design-time evaluation cannot authorize diagnostics from fallback compiler inputs. Document and workspace pulls return an internal error (`-32603`) retaining the actual SDK cause; genuine supersession remains retryable (`-32802`, `retriggerRequest: true`). Successful SDK repair produces a fresh result identity. The failure applies to the selected compiler context and its in-memory dependencies, leaving independent valid owners available (#488).
- Any other refusal by the compiler, such as a document outside every project, is settled for the current inputs. A document pull answers server-cancelled (`-32802`) with the compiler's cause and `retriggerRequest: false`, so the editor keeps what it showed rather than an empty report. A workspace pull reports every other document and leaves the refused one as the editor had it, never retiring it as clean. Neither is asked again until the workspace changes, which refreshes: told it could retry at once, VS Code re-pulled one such document 165,000 times in thirteen minutes until its extension host stopped responding (#527).

### [DIAG-TRUTH-RECOVERY] Compiler Recovery

A restarted compiler receives the selected workspace and current analyzer policy before it can answer semantic or diagnostic requests. Open documents are replayed from the authoritative host VFS, preserving unsaved text. The host retains bounded workspace/configuration inputs and weak access to the VFS; it retains no second buffer store or diagnostic result cache.

Workspace restoration and document replay run under the same FIFO transport lock as the requesting operation. If restoration fails, the host returns a retriable request error and the session stays unrestored, so no request is answered from an empty workspace. It discards the compiler connection only when the compiler stopped answering. A selected workspace the compiler refuses, such as a root that holds several solutions, keeps its compiler: a respawned compiler refuses the same workspace, and discarding the connection on every attempt respawned it without end. Each later request offers the workspace again, and the first one the compiler accepts restores the session. A selected workspace that no longer exists, such as a scratch solution a scaffold or a test deleted, is not replayed while it is missing: its restoration can never succeed, and discarding the connection on every attempt respawned the compiler without end. The compiler is restored without it, and with it again once it is back. Likewise an open buffer the restored compiler refuses, such as one in a folder deleted since it was opened, stays outside the compiler as it was before the restart: the compiler answered, so the session is sound, and failing the restore over that buffer respawned the compiler and replayed it without end. Only a refused workspace or a compiler that stops answering mid-replay fails the restore. The first successful pull after recovery must include both closed-file compiler errors and current unsaved-buffer errors from the selected workspace.

Ordinary workspace replacement has the same atomic replay requirement even when the compiler process has not restarted. A solution-selection scheduling acknowledgement may precede the compiler load; editor text delivered before or during that load remains authoritative afterward. Before releasing the transport, the host enumerates the new graph's source metadata and replays its current open buffers. Open documents excluded by explicit selection must not re-adopt their former owners. Crash recovery continues replaying all open owners. The unchanged native cancellation regressions verify current errors, retired scope, a still-held obsolete source read and the original compiler process ([#491](https://github.com/Nimblesite/SharpLsp/issues/491)).

### [DIAG-TRUTH-LIMITS] Limits

- The first pull during workspace load may be incomplete. The response reflects the current snapshot; after [DIAG-RESTORE], project-reference and NuGet types are resolved, but source-generator output may still be missing.
- The remedy for "incomplete but not wrong" is `workspace/diagnostic/refresh`. Generator output materializing fires a `WorkspaceChanged` event → refresh → re-pull → complete result.
