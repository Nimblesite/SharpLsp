# Scripting and File-Based Apps Specification `[SCRIPT-SPEC]`

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, must have its assertions, input permutations and tied proofs before it goes in. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

**Parent:** [SHARPLSP-SPEC.md](SHARPLSP-SPEC.md)

## Overview `[SCRIPT-OVERVIEW]`

SharpLsp provides semantic support for three distinct project-less .NET formats:

| Format | Extension | Compilation model | Reference resolution |
|---|---|---|---|
| C# file-based app | `.cs` | `SourceCodeKind.Regular`, real SDK build | `#:package` / `#:project` / `#:sdk` via MSBuild |
| C# script | `.csx` | `SourceCodeKind.Script` | `#r` / `#load` via Roslyn script resolvers |
| F# script | `.fsx`, `.fsscript` | FSI script compilation | `#r "nuget:"` / `#load` / `#I` via FCS |

A project-less `.cs` app and F# script MUST provide the same completion, hover, definition, rename, and diagnostic quality as project-owned code.

### Why directory globbing is wrong `[SCRIPT-ANTIPATTERN]`

Never construct a project-less workspace by globbing every `.cs` file in its directory:

- A file-based app contains one root plus its explicit `#:include` closure.
- Globbing combines sibling apps, causing false `CS0017` and duplicate-type diagnostics.
- Globbing reads generated output, `obj/`, and unrelated source outside the declared closure.
- Ignoring `#:` directives makes editor semantics diverge from `dotnet run file.cs`.

The compilation closure is derived from the file, never the directory.

## Taxonomy and detection `[SCRIPT-TAXONOMY]`

### Document kind `[SCRIPT-DETECT]`

Every opened document resolves to exactly one `DocumentKind` before any workspace is created:

| Kind | Trigger |
|---|---|
| `ProjectOwned` | An owning `.csproj`/`.fsproj` is found by [SCRIPT-CONE] |
| `CSharpFileBasedApp` | `.cs`, no owning project |
| `CSharpScript` | `.csx` |
| `FSharpScript` | `.fsx`, `.fsscript` |
| `FSharpLooseSource` | `.fs`, no owning project — checked in its own context, like a script |
| `FSharpSignature` | `.fsi`, no owning project — syntax-only per [SCRIPT-FSX-FSI] |
| `Unsupported` | Any other extension |

Classification uses extension plus cone search, never content sniffing. `Unsupported` documents MUST NOT initialize or latch a sidecar workspace; a later supported document must still initialize it.

Implementations: [document_kind.rs](../../src/sharplsp/src/document_kind.rs), [SolutionLoader.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/SolutionLoader.cs), and [WorkspaceManager.SingleFile.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/WorkspaceManager.SingleFile.cs).

### Project cone precedence `[SCRIPT-CONE]`

Before treating a document as project-less, SharpLsp walks from its directory toward the filesystem root. The first directory containing `*.sln`, `*.slnx`, `*.csproj`, or `*.fsproj` wins and classifies the document as `ProjectOwned`.

The walk stops at the first of:
- a directory containing a project or solution file,
- the LSP workspace root (if one was supplied by the client),
- a directory containing `.git`,
- the filesystem root.

The project wins inside a project cone, matching `dotnet run` when a project exists in the working directory.

A `.csx` or `.fsx` file is never `ProjectOwned`; MSBuild does not compile scripts by default.

The host walks the cone in [cone.rs](../../src/sharplsp/src/paths/cone.rs), one directory listing per level. A project-owned document opened with no workspace root is sent to its language's compiler by file path, and that compiler loads the project that compiles it: Roslyn when the document arrives, FCS as part of `workspace/open`, so a signature file opened first loads its project too.

### Compilation closure `[SCRIPT-CLOSURE]`

| Kind | Closure |
|---|---|
| `CSharpFileBasedApp` | root `.cs` + transitive `#:include` expansion |
| `CSharpScript` | root `.csx` + transitive `#load` expansion |
| `FSharpScript` | root `.fsx` + transitive `#load` expansion (computed by FCS) |

Closure expansion does not re-add files and reports cycles as diagnostics. It is bounded at **64 files** and **8 levels**; exceeding either bound truncates expansion and emits a warning.

## C# file-based apps `[SCRIPT-FILEBASED]`

Targets the [.NET 10 file-based app model](https://learn.microsoft.com/en-us/dotnet/core/sdk/file-based-apps).

Implementations: [FileLevelDirectives.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/FileLevelDirectives.cs), [DocumentClosure.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/DocumentClosure.cs), and [WorkspaceManager.SingleFile.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp/Workspace/WorkspaceManager.SingleFile.cs).

### Directive parsing `[SCRIPT-FILEBASED-DIRECTIVES]`

File-level directives are parsed **off the Roslyn CST**, never with regular expressions or string matching. Roslyn 5.6+ lexes `#:` as `IgnoredDirectiveTriviaSyntax` and `#!` as `ShebangDirectiveTriviaSyntax`. The parser walks leading trivia of the compilation unit and collects these nodes.

Supported directives, matching the SDK exactly:

| Directive | Grammar | Notes |
|---|---|---|
| `#:sdk` | `#:sdk <Name>` or `#:sdk <Name>@<Version>` | Defaults to `Microsoft.NET.Sdk` |
| `#:package` | `#:package <Name>`, `<Name>@<Version>`, `<Name>@*` | Bare name requires central package management |
| `#:project` | `#:project <path>` | Path to a project file **or** a directory containing one |
| `#:property` | `#:property <Name>=<Value>` | Value may contain MSBuild expressions |
| `#:include` | `#:include <path>` | Literal path, glob, or MSBuild property |

`#:include` maps to item types by extension, per the SDK: `*.cs` → `Compile`, `*.resx` → `EmbeddedResource`, `*.json` → `None`, `*.razor` → `Content`. Only `Compile` items participate in the semantic closure and are ever parsed as C#; the rest are recorded on the closure and written as items of the synthesized project, so it stays faithful. An include whose extension maps to no item type is skipped and recorded as a closure issue.

Directives must appear before the first non-trivia token. A `#:` directive that appears after real code is reported as a diagnostic at its own location, matching compiler behavior.

### Shebang `[SCRIPT-FILEBASED-SHEBANG]`

A leading `#!` line is valid in a file-based app and must not produce a diagnostic. Because Roslyn lexes it as `ShebangDirectiveTriviaSyntax`, no text preprocessing is required — the file is passed to Roslyn verbatim. SharpLsp must never strip, rewrite, or offset the shebang line, because doing so would desynchronize LSP positions from the on-disk text.

### Reference resolution `[SCRIPT-FILEBASED-REFERENCES]`

Reference resolution has two tiers. Tier 1 is correct; tier 2 is a bounded degradation.

#### Tier 1 — synthesized project + real restore `[SCRIPT-FILEBASED-REFERENCES-MSBUILD]`

1. Synthesize an MSBuild project equivalent to the SDK's virtual project from the parsed directives. The project is constructed through `Microsoft.Build.Construction.ProjectRootElement` — an actual XML DOM — and never by string concatenation, per the repo's structured-file rule.
2. Write it to a deterministic per-app work directory keyed by a hash of the root file's full path, mirroring the SDK's `<temp>/dotnet/runfile/<appname>-<appfilesha>/` scheme. This is build state, not a semantic-result cache.
3. Run `dotnet restore` on it.
4. Load it through the **existing** `MSBuildWorkspace` path.

The resulting references, implicit usings, analyzers, framework references, and language version MUST match `dotnet build file.cs`.

Defaults applied when no directive overrides them, matching the SDK: `TargetFramework` from the resolved SDK band, `ImplicitUsings=enable`, `Nullable=enable`, `OutputKind=ConsoleApplication`, `PublishAot=true`, `PackAsTool=true`. `PublishAot`/`PackAsTool` do not affect semantics but are carried so `dotnet project convert` parity holds.

Restore runs from the app directory and MUST honor `Directory.Build.props`, `Directory.Build.targets`, `Directory.Packages.props`, `nuget.config`, and `global.json`.

#### Restore turns `[SCRIPT-FILEBASED-REFERENCES-TURNS]`

A folder of loose files opens one app per file, and each restore is a `dotnet` process and an MSBuild host. At most two apps of a workspace restore at once; the rest keep their tier 2 answers until their turn. An app whose directives change while it waits gives up that turn, so only its latest directives are restored.

#### Tier 2 — in-memory reference assemblies `[SCRIPT-FILEBASED-REFERENCES-FALLBACK]`

When the .NET SDK is unavailable, restore fails, or restore has not yet completed, the sidecar builds an `AdhocWorkspace` using `Basic.Reference.Assemblies` for the target framework band. This gives immediate BCL-level IntelliSense with zero I/O so the editor is never dead while restore runs.

Tier 2 is explicitly **incomplete**: `#:package` references are unresolved, so symbols from NuGet packages will not bind. The sidecar must publish an informational diagnostic naming the reason, and must upgrade to tier 1 automatically when restore succeeds.

The notice carries a distinct code per state, because the two states have opposite lifetimes and the host must tell them apart without reading prose:

| Code | State | Lifetime |
|---|---|---|
| `SLSPC0002` | Restore or MSBuild evaluation has not finished | Transient — cleared by the tier-1 upgrade |
| `SLSPC0001` | Restore terminally failed | Persistent until the directives change |

Upgrading to tier 1 replaces the project's references, compilation options, and parse options in place. That is invisible to an editor holding a published diagnostic set, so the host MUST republish a document's diagnostics until the `SLSPC0002` notice clears ([DIAG-PUSH-GATE](DIAGNOSTICS-SPEC.md)). Without it the editor keeps the tier-2 placeholder's phantom `CS0246`s forever even though hover and completion already bind the restored package.

Tier 2 must never be silently presented as a successful full load. `workspace/status` reports `filebased-degraded` in this state.

### Parse options `[SCRIPT-FILEBASED-PARSEOPTIONS]`

`LanguageVersion` is resolved from the target framework band, not hardcoded to `Preview`. `Preview` enables unstable features that the user's SDK may reject, producing editor-only false negatives. `LanguageVersion.Latest` is used when the band cannot be determined.

Before the synthesized project is restored (tier 2), the version is: a `#:property LangVersion=…` when the app has one; else the C# that ships with the `netN.0` of a `#:property TargetFramework=…` (.NET 8 → C# 12, .NET 9 → C# 13, .NET 10 → C# 14); else `Latest`. After restore (tier 1), MSBuild's own answer replaces it.

### Entry points `[SCRIPT-FILEBASED-ENTRYPOINT]`

A file-based app root file carries top-level statements. `#:include`d `.cs` files may add types, methods, and namespaces but **may not** add top-level statements — the SDK forbids it. SharpLsp reports a violation as a diagnostic on the offending included file rather than allowing a confusing `CS0017` from the compiler: the error `SLSPC0004` on the included file's first top-level statement, naming the root file. The compiler's own `CS8802` ("only one compilation unit can have top-level statements") is not shown in a file-based app: it names neither the rule nor the root, and can land on the root itself.

## C# scripts `[SCRIPT-CSX]`

`.csx` is Roslyn scripting, **not** a file-based app. Conflating the two is a correctness bug: `#r` and `#load` are script-only, `#:` directives are file-based-only, and the two use different `SourceCodeKind` values.

### Parse and compilation options `[SCRIPT-CSX-OPTIONS]`

- `CSharpParseOptions` with `kind: SourceCodeKind.Script`. This enables top-level statements, declarations, and a trailing expression.
- `OutputKind.DynamicallyLinkedLibrary`.
- Script default imports applied as global usings: `System`, `System.IO`, `System.Collections.Generic`, `System.Console`, `System.Diagnostics`, `System.Dynamic`, `System.Linq`, `System.Linq.Expressions`, `System.Text`, `System.Threading.Tasks`.

### Directive resolution `[SCRIPT-CSX-RESOLVERS]`

- `#load` is resolved by a `SourceReferenceResolver` rooted at the script's directory, feeding [SCRIPT-CLOSURE] expansion.
- `#r "assembly.dll"` is resolved by a `MetadataReferenceResolver` rooted at the directory of the file that names it (the script, or a `#load`ed file). An assembly that is not there gets the compiler's own `CS0006` on its directive. `CS0006` is a declaration diagnostic of the compilation, which a document's semantic model does not carry, so the sidecar adds it for scripts; without that an unresolved reference says nothing.
- `#r "nuget: Pkg, Version"` requires NuGet resolution and is **out of scope for phase 1**. It must produce a clearly-worded unresolved-reference diagnostic, never a silent wrong answer: the warning `SLSPC0003` on the directive, naming the package and the two ways to get its symbols (an assembly path, or a file-based app with `#:package`), in place of a `CS0006` that would call the package a missing file.

## F# scripts `[SCRIPT-FSX]`

F# scripts use FCS directive resolution; SharpLsp MUST NOT reimplement it.

Implementation: [FSharpWorkspace.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpWorkspace.fs).

### Project options `[SCRIPT-FSX-OPTIONS]`

`FSharpChecker.GetProjectOptionsFromScript` is the single entry point. It resolves `#r`, `#r "nuget:"`, `#I`, and `#load` closures, selects the framework references, and returns `FSharpProjectOptions` directly consumable by the existing `parseAndCheckOnce` pipeline.

Every implicit root-source read made during option resolution uses that request's supplied source snapshot, including source-range construction. A cancelled saved-file read cannot delay a later unsaved edit. The public FCS filesystem hook carries only a task-local reference to the current root input; it retains no result cache and restores the caller's scope when resolution ends.

Invocation parameters:
- `assumeDotNetFramework = false`
- `useSdkRefs = true`
- `useFsiAuxLib = true` — makes the `fsi` object bind, so `fsi.CommandLineArgs` resolves.
- `previewEnabled` follows the resolved language version.

### Current compiler inputs and diagnostics `[SCRIPT-FSX-DIAGNOSTICS]`

The published sidecar includes the SDK's `FSharp.Compiler.Interactive.Settings.dll` required by `useFsiAuxLib`. Script resolution enables FCS simple resolution so a missing assembly reference produces the compiler's real diagnostic rather than an empty successful report.

Every script edit refreshes its compiler input options before the sidecar acknowledges the change, so the next semantic query observes the current `#r` and `#load` directives. Changed source membership triggers diagnostic invalidation. Compiler input options may persist; computed diagnostic arrays remain request-local, with result reuse owned by [DIAG-ARCHITECTURE-SALSA](DIAGNOSTICS-SPEC.md).

Compiler option-resolution errors appear once on their actual owning script range; a global setup failure belongs to the root script at 0:0. Invalid compiler inputs report their real setup failures before semantic or analyzer work can invent downstream errors. Repairing and reintroducing a missing reference must clear and restore the error without restarting the editor, including after explicit workspace reloads. Valid `fsi` bindings and relative references to real SDK-built assemblies remain error-free and resolve their actual types without a preceding diagnostic request.

### Preprocessor symbols `[SCRIPT-FSX-SYMBOLS]`

Scripts opened in the editor define both `INTERACTIVE` and `EDITING`. `COMPILED` is **not** defined. Getting this wrong makes `#if INTERACTIVE` blocks appear greyed-out-dead in the editor while being live at runtime.

### Script arguments `[SCRIPT-FSX-ARGUMENTS]`

`fsharp.script_arguments` in `sharplsp.toml` lists extra compiler arguments every script is checked with, as `dotnet fsi` would be started with them: `--define:`, `--langversion:`, `--nowarn:`, `--warnaserror:`. They follow the arguments of [SCRIPT-FSX-SYMBOLS], so a script reads the same under the editor as it runs. The host sends them to the F# sidecar as the fifth field of `diagnostics/configure`; an older host sends none. A change of the setting applies without a restart: the next check of every script uses the new arguments. Projects are unaffected, since their arguments are MSBuild's.

### NuGet references `[SCRIPT-FSX-NUGET]`

`#r "nuget: ..."` resolution is performed by FCS's dependency manager and requires network or local package-store access. It is slow on first use (seconds). Resolution runs off the request path; the script is first checked without the package references so the editor is responsive, then re-checked once resolution completes and diagnostics are republished.

The package directives are read from the script's syntax tree. Until a directive set has been resolved once, the script's options are those of its text with those directives blanked, so hover, completion and navigation answer at once; the whole text resolves in the background ([FSharpScriptPackages.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp/FSharpScriptPackages.fs)). While it does, the script's diagnostics are one `SLSPF0002` information notice and nothing else: what a check without the packages finds is not the truth about the script, so no phantom error is shown for a namespace a package will bring. When the resolution lands the sidecar raises `diagnostics/refresh`; a client served by `textDocument/publishDiagnostics` is re-fetched until the notice is gone. An edit that leaves the directives unchanged never resolves again.

### Signature files `[SCRIPT-FSX-FSI]`

A `.fsi` signature file with no owning project has no meaningful semantic closure. It is served syntax-only (document symbols, folding, selection range) by the Rust host, and no F# sidecar workspace is opened for it.

## Host routing `[SCRIPT-ROUTE]`

### Lazy workspace initialization `[SCRIPT-ROUTE-LAZY]`

When nothing was opened in a compiler before a document arrives, the host defers that compiler's `workspace/open` until the first `textDocument/didOpen` of its language that resolves to a supported `DocumentKind`. That is the case when the LSP client supplies no workspace root.

Requirements:
- Each compiler keeps its own latch, set when any `workspace/open` is asked of it, an eager or a selected one included, even while that open is still queued. A `didOpen` for an `Unsupported` document asks nothing of any compiler, so a later `.cs`/`.fs` open still initializes.
- Only the sidecar matching the document's language is started. Opening a `.cs` file must not spawn the F# sidecar and vice versa.
- The second language's sidecar is started on demand when a document of that language is first opened, through the same lazy open, so a mixed-language folder works without a restart and a project's source opened second loads its project.
- Lazy initialization performs the same steps as eager initialization — workspace open, analyzer configuration, diagnostics wiring, then health monitoring. It must share one implementation with the eager path rather than duplicating a subset of it.

### Workspace target `[SCRIPT-ROUTE-TARGET]`

The host sends the **file path**, not the parent directory, for script and file-based documents. The parent directory is meaningful only for `ProjectOwned` documents. Sending a directory is what forces the sidecar into directory-globbing and is prohibited.

### Health monitor ordering `[SCRIPT-ROUTE-HEALTH]`

Per [SIDECAR-HEALTH-ACTIVITY](SIDECAR-LIFECYCLE-SPEC.md), the per-language supervisor sends no ping until `workspace/open` and generation bootstrap complete. Eager and lazy callers MUST NOT start another health task; workspace open uses its 600-second response budget without a competing transport-locking ping.

## Lifecycle `[SCRIPT-LIFECYCLE]`

### Directive edits `[SCRIPT-RELOAD]`

Editing a `#:package`, `#:project`, `#:sdk`, or `#:include` directive changes the compilation closure and reference set. On `didChange`, the sidecar re-parses directives from the in-memory text and, if the directive set changed, schedules a workspace reload debounced by `sharplsp.toml`'s `server.debounce_ms`. Text-only edits never trigger reload.

The project falls back to its tier-2 references at once, and the package restore waits out the window: a later directive edit inside it supersedes the earlier one, whose packages are never restored. The host sends the window to the sidecar as the fourth field of `diagnostics/configure`; an older host sends none and the reload is immediate.

### Closure membership changes `[SCRIPT-RELOAD-CLOSURE]`

A file entering or leaving the `#:include` / `#:load` closure adds or removes a Roslyn document. Removal must also clear published diagnostics for that file, otherwise stale squiggles persist in files no longer part of the app.

The sidecar raises `diagnostics/refresh` when a closure's membership changes. For a client served by `textDocument/publishDiagnostics`, the host then reconciles what it published with the documents the compiler lists: a file that left and that the editor does not hold open is published empty, and a file that entered is published. The app's implicit usings are a synthetic document: it is never listed, so nothing is published for it.

A `didChange` can arrive for **any** member of a closure, not just its root: the host re-syncs on-disk text for every file it has published diagnostics against, and an `#:include`d file the editor never opened is one of them. The refresh is therefore always re-expanded from the **root** recorded on the project, with the changed file's in-memory text substituted wherever it appears in the closure. Re-expanding from the changed file instead treats a member as if it were a root, yields a closure that does not contain the real root, and prunes the root out of its own project — leaving the document the user is editing with no Roslyn document at all.

### Multiple roots `[SCRIPT-MULTIROOT]`

Two file-based apps in one directory are two independent compilations. The sidecar keeps a map of root path → workspace and never merges them. Opening `foo.cs` and `bar.cs` from the same folder yields two closures, not one project containing both.

## Error handling and degradation `[SCRIPT-DEGRADE]`

- A file with no supported document kind returns a `Result` failure, never an empty synthetic workspace.
- A directory with no solution or project is valid: `OpenCoreAsync` records a project-less root and returns success, deferring workspace creation to the first document update. Each loose file becomes an independent ad-hoc project per [SCRIPT-ANTIPATTERN]. `IsLoaded` remains false until a document arrives.
- The F# sidecar opens a directory or selection with no F# project as an empty workspace and returns success. A script that no loaded project compiles is never project-owned ([SCRIPT-DETECT]): hover, completion, navigation and the other semantic queries check it in its own context from its own directives ([SCRIPT-FSX-OPTIONS]), whether no workspace loaded or a project beside it does not list it (#497).
- Multiple candidate solutions are ambiguity, not project absence. `SolutionLoader.FindAmbiguousSolutions` MUST return an error naming every candidate and the `csharp.solution_path` resolution setting from [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH], never enter project-less mode.
- Any I/O during closure expansion is wrapped; a failure to read one included file degrades that file only and is reported as a diagnostic, leaving the rest of the closure loaded.

## Performance `[SCRIPT-PERF]`

| Operation | Target |
|---|---|
| Classification + cone search | <5ms |
| Tier 2 workspace ready (first IntelliSense) | <300ms |
| Tier 1 workspace ready (restore assets current) | <1.5s |
| Tier 1 workspace ready (cold restore) | <10s, non-blocking |
| Directive re-parse on keystroke | <1ms |

Cone search is bounded by [SCRIPT-CONE] and must not stat the whole tree.

## Security `[SCRIPT-SECURITY]`

- Opening a file must never cause SharpLsp to read files outside the declared closure. Directory-wide reads are prohibited by [SCRIPT-ANTIPATTERN].
- `#:include` and `#load` paths that escape the root file's directory are permitted (the SDK permits `../`) but are logged at debug level.
- Tier 1 `dotnet restore` may execute package build logic, so it runs only for opened documents, never speculatively across a directory.
- No script is ever executed to obtain type information. All analysis is compile-time.

## Testing `[SCRIPT-TESTS]`

Tests drive real sidecars over IPC with real files: [WorkspaceManagerSingleFileTests.cs](../../src/sidecars/SharpLsp.Sidecar.CSharp.Tests/WorkspaceManagerSingleFileTests.cs) and [FSharpScriptTests.fs](../../src/sidecars/SharpLsp.Sidecar.FSharp.Tests/FSharpScriptTests.fs).

Required coverage:
- `.cs` file-based app: BCL completion resolves; hover on `Console.WriteLine` binds.
- `.cs` file-based app with `#:package`: the package's symbols bind after restore (tier 1).
- `.cs` file-based app with `#:include`: symbols from the included file resolve from the root.
- Two file-based apps in one directory produce **no** duplicate-entry-point diagnostic.
- Shebang line produces no diagnostic and does not shift reported positions.
- `.csx`: top-level statement and `#load` closure resolve.
- `.fsx`: `let` binding hover and `#load` closure resolve.
- `.fsx` with `#r "nuget:"`: resolves after dependency resolution completes.
- Opening a `.md` first, then a `.cs`, still initializes the C# workspace (latch regression test).
- Opening a `.cs` does not spawn the F# sidecar (and vice versa).
- A directory with an ambiguous multi-solution layout returns an error, not a synthetic workspace.
