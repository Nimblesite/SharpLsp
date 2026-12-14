---
layout: layouts/docs.njk
title: F# Language Support
description: "F# in VS Code with SharpLsp, powered by the F# Compiler Service: IntelliSense, navigation, rename, quick fixes, analyzers, Fantomas formatting and F# Interactive."
---

# F# Language Support

F# is a **first-class citizen** in SharpLsp. The Rust LSP host routes F# semantic requests to a long-running .NET 10 sidecar built on the [F# Compiler Service (FCS)](https://fsharp.github.io/fsharp-compiler-docs/). SharpLsp also contains Fantomas integration and its own FCS-backed analyzers, but only features routed and advertised by the host are described as available below.

[FsAutoComplete (FSAC)](https://ionide.io/Tools/fsac.html), the engine behind Ionide, is the parity target. SharpLsp has a broad working surface today, but it does **not** yet claim full FSAC parity.

{% video "fsharp-language" %}

## Feature Status

| Feature | Status | Current behavior |
|---|---|---|
| Completion | Supported | Members, in-scope symbols and unopened-namespace suggestions, with auto-`open` insertion |
| Hover | Supported | FCS signature and XML documentation from the live buffer |
| Signature help | Supported | Overloads and active-parameter selection |
| Definition, type definition, declaration | Supported | Source and metadata navigation |
| Implementation | Supported | Overrides, interface implementations and derived types; falls back to the declaration when nothing implements the symbol |
| Find references | Supported | Project-wide within the loaded F# project |
| Document highlight | Supported | References in the current document |
| Rename | Supported | Prepare + project-wide multi-document edit |
| Document symbols / outline | Supported | FCS navigation items with nesting |
| Workspace symbols | Supported | F# documents are queried through FCS |
| Code actions / quick fixes | Supported | Compiler-driven and generated actions listed below |
| Code Lens | Supported | Reference counts for top-level definitions |
| Inlay Hints | Supported | Type, parameter-name, and Pipeline type hints |
| Semantic Tokens | Supported | Full, range, and delta responses |
| Diagnostics | Supported | FCS compiler diagnostics plus SharpLsp analyzers |
| Call Hierarchy | Supported | Incoming and outgoing calls |
| Type Hierarchy | Partial | Sidecar and host handlers exist; client capability advertisement is still pending |
| Formatting (Fantomas) | Not exposed | Implemented in the sidecar but intentionally not advertised or routed by the host |
| Folding / Selection Range | Supported | The Rust host uses the F# tree-sitter grammar for both syntax features |
| F# Interactive | Supported | VS Code commands for sending code, starting FSI, and generating signatures |
| CPU and memory profiling | Supported | Heat bars on `.fs` lines, closures and pipeline stages by name, records and unions painted where they are built |

## IntelliSense

### Completion

FCS `GetDeclarationListInfo` supplies members, in-scope symbols and prefix-filtered candidates from unopened namespaces so completion stays responsive even on large solutions. Accepting an import completion inserts the corresponding `open`. Edits to an unchecked F# project never build its incremental builder on the request pump, keeping typing and queries non-blocking. See [Code Completions](/docs/completions/).

### Hover and Signature Help

Hover renders F# signatures and documentation as Markdown. Signature help uses FCS method-group information to show overloads and the active parameter. Both operate on unsaved editor content because `didOpen` and `didChange` text is synchronized to the F# sidecar.

### Inlay Hints

SharpLsp provides:

- inferred type hints for bindings;
- parameter-name hints at call sites;
- pipeline type hints for values flowing through `|>`.

The VS Code settings `sharplsp.inlayHints.typeInference`, `sharplsp.inlayHints.parameterNames`, and `sharplsp.inlayHints.pipelineTypes` are exposed but are not yet applied by the production extension. All generated hint categories may therefore appear regardless of those values.

## Navigation and Rename

Definition, type definition, declaration, references, highlight, and rename resolve through FCS symbol uses. References and rename scan the loaded F# project and can return edits in multiple files. Go to Implementation finds overrides, interface implementations and derived types across the declaring project and the projects that reference it, and falls back to the declaration when nothing implements the symbol. Metadata symbols from the BCL or NuGet packages can open generated read-only decompiled source.

Cross-language hierarchy edges still need a shared symbol index. A loaded F# solution can contain multiple `.fsproj` projects; project references are checked from source in memory.

In VS Code, a workspace with one solution opens it automatically. When it contains several `.sln` or `.slnx` files, SharpLsp asks which one to open and loads that selection in the compilers for the languages it contains, so an F#-only solution never starts the C# sidecar.

## Code Actions and Quick Fixes

The F# sidecar currently exposes these actions when their context is valid:

| Trigger or context | Action |
|---|---|
| `FS0039` unresolved name | Add a resolving `open`, qualify the use, or add an applicable `open type` |
| `FS1182` unused value | Prefix the binding with `_` |
| `FS0020` ignored result | Add `|> ignore` |
| `FS0025` incomplete match | Add a wildcard arm |
| `FS0026` redundant case | Remove the redundant pattern |
| `FS0001` supported type mismatch | Insert a known conversion |
| Discriminated-union match | Generate missing union cases |
| Record expression | Generate missing record fields |
| Interface implementation | Generate member stubs |
| `SLSPF0101` | Remove an unused declaration |
| `SLSPF0102` | Remove an unused `open` |
| `SLSPF0103` | Simplify a redundant qualified name |
| `FS0760` | Add `new` for an `IDisposable` construction |

`FS0039` also offers **Replace with '…'** for the closest names in scope. Batch fixes for `SLSPF0101`–`SLSPF0103`, `FS1182`, and `FS0760` support document, project, and solution scopes with optional build enforcement; see [Fix All & Rule Enforcement](/docs/fix-all/).

## Diagnostics and Analyzers

FCS compiler diagnostics are combined with SharpLsp's analyzers:

| Analyzer | Code | Scope |
|---|---|---|
| Unused symbol / dead code | `SLSPF0101` | Project-wide |
| Unused `open` | `SLSPF0102` | Current file |
| Redundant qualifier | `SLSPF0103` | Current file |

`[analyzers] dead_code = true` enables dead-code analysis (accounting for cross-language C# references so symbols used from C# are not falsely flagged). With `monorepo = false`, unreachable private/internal symbols are warnings and public symbols are treated as possible external API. With `monorepo = true`, unused public symbols are also reported and escalated to errors. All `SLSPF01xx` rules respect `dotnet_diagnostic.<id>.severity` in `.editorconfig`.

FSharpLint runs on every checked F# file while `diagnostics.analyzers_enabled` is on. Its `FLxxxx` rules arrive as warnings linked to the rule's documentation, configured by the nearest `fsharplint.json` above the file. If a lint run fails, `SLSPF0104` says so and the compiler diagnostics still show.

## Formatting

SharpLsp does not advertise LSP formatting. The F# sidecar contains Fantomas document and range-formatting code, but the host intentionally sequesters it. Use a dedicated Fantomas integration for formatting until routing is enabled.

## F# Interactive

The VS Code extension provides:

| Command | Action |
|---|---|
| `F# Interactive: Send Selection` | Evaluate the current selection |
| `F# Interactive: Load File` | Send the active file |
| `F# Interactive: Start New Session` | Start or focus the terminal-backed session |
| `F#: Generate Signature File (.fsi)` | Generate an `.fsi` signature |

FSI uses the .NET 10 SDK located or installed during extension activation. Extra arguments come from the trusted-workspace VS Code setting `sharplsp.fsi.extraArgs`; they are not read from `sharplsp.toml`.

## Profiling

The SharpLsp profiler attaches to any running .NET process, so F# programs get CPU profiling, heap snapshots and leak suspects without a restart. It reads F#'s compiled code: closures and pipeline stages keep their compiler names, records and union cases are painted on the line that builds them, and a module value that holds a leak is named as in source. See [Profiling F#](/docs/fsharp-profiling/).

{% video "profiler-fsharp" %}

## Editor-Agnostic Protocol

SharpLsp prefers standard LSP methods for completion, hover, navigation, symbols, diagnostics, code lens, and hierarchies. VS Code is the supported client today; other editor integrations are still being prepared.

## Current Parity Gaps

The main remaining F# gaps are:

- host-routed Fantomas formatting;
- full `.fsx` semantic parity and FSAC documentation endpoints;
- cross-language hierarchies;
- standard client advertisement for type hierarchy.

<p class="next-link"><a href="/docs/diagnostics/">Next: Diagnostics <span aria-hidden="true">→</span></a></p>
