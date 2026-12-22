---
layout: layouts/docs.njk
title: Configuration
description: "Configure SharpLsp: workspace server settings in sharplsp.toml, client settings under sharplsp.* in VS Code, where the file lives, and monorepo mode."
eleventyNavigation:
  key: Configuration
  order: 9
---

# Configuration

<img src="/assets/screenshots/docs/configuration.webp" alt="sharplsp.toml open beside the Shop solution, with its server, csharp, fsharp, diagnostics and analyzers sections" width="2400" height="1500">

SharpLsp has two configuration surfaces:

{% video "configuration" %}

- workspace-level server settings in `sharplsp.toml`;
- client and UI settings under `sharplsp.*` in VS Code.

They are not interchangeable. In particular, FSI arguments and inlay-hint display settings are VS Code settings, not TOML fields.

## sharplsp.toml Location

Place `sharplsp.toml` beside your solution or project. SharpLsp starts at the workspace root and walks upward; the first file found is used. In single-file mode it starts from the server's current directory.

The schema uses `deny_unknown_fields`. A misspelled or unsupported key is a startup error.

## Complete TOML Schema

```toml
[testing]
configuration = "Debug"

[debug.exceptions]
break_on = "editor"
just_my_code = true
external_code = "throw-site"
ignore = []

[server]
log_level = "info"
debounce_ms = 150

[csharp]
enabled = true
solution_path = ""

[fsharp]
enabled = true
script_arguments = []

[diagnostics]
analyzers_enabled = true
solution_wide_analysis = true
project_filter = []
min_severity = "hint"
max_per_file = 0
refresh_debounce_ms = 2000
auto_restore_on_open = true

[analyzers]
dead_code = true
monorepo = false

[profiler]
max_concurrent_sessions = 5
output_directory = ".sharplsp/profiles"

[nuget.vulnerabilities]
critical = "error"
high = "error"
moderate = "warning"
low = "information"
enforce_in_build = false

[templates]
extensions = []

[verify]
verifiers = []
verify_on_save = true
timeout_secs = 30
generate_tests_on_verify = false

[verify.paths]
# Map any verification tool name to an explicit executable path; omitted tools resolve from PATH.
```

Every field is optional. Omitted fields use the values shown above.

## Testing and Debugging

`testing.configuration` selects the MSBuild configuration for test discovery, execution, coverage and debugging. It defaults to `Debug`, even when the project defaults to Release. Set it to `Release` or a custom configuration when needed; changes apply to the next operation. Selected tests build their owning projects and dependencies incrementally. Unrelated test projects are excluded, and a failed build never runs stale assemblies.

For exception debugging, set `debug.exceptions.break_on` to `all` to stop on handled throws, or `unhandled` to stop only on terminal exceptions. `editor` follows the debugger's exception checkboxes. Just My Code skips handled exceptions in external code. With `just_my_code = false`, external throws also stop: `external_code = "throw-site"` shows their original source, while `"user-boundary"` shows the caller in your code and preserves the exception details. An explicit launch `cwd` defines the user-source root; otherwise workspace folders are used.

`user-unhandled` stops only when an exception escapes your own handlers, and turns Just My Code on. `ignore` lists exact, fully qualified CLR type names to skip, such as `System.OperationCanceledException`; an unhandled exception that ends the process still stops. To change the policy for one debug session, add an `exceptionPolicy` object with the same field names to its `launch.json` configuration.

The test platform's own DLLs can be prebuilt in Release. Their debugger warnings do not mean your test assembly was compiled in Release.

## Template Files

A template language that compiles through a source generator can get C# hover, completion, go to definition, references, rename and diagnostics in its own files, the way Razor does. List its file extensions:

```toml
[templates]
extensions = [".nwui"]
```

It works when the template is an `AdditionalFiles` item of the project and the generator emits each piece of your C# under a `#line` directive that names the template, at the same columns, with its own scaffolding under `#line hidden`. Markup features stay with the language's own editor extension. In VS Code, set `sharplsp.templates.extensions` instead: the extension sends those files to the server and passes the list on.

## Settings That Affect Runtime Behavior

| Field | Behavior |
|---|---|
| `csharp.enabled` | Starts or skips the C# sidecar |
| `csharp.solution_path` | Selects a `.sln` or `.slnx`, absolute or relative to the workspace |
| `fsharp.enabled` | Starts or skips the F# sidecar |
| `fsharp.script_arguments` | Extra compiler arguments every F# script is checked with, as `dotnet fsi` would be started with them, such as `--define:CI` or `--langversion:preview`; empty by default and updates live |
| `diagnostics.analyzers_enabled` | Enables F# and C# analyzer diagnostics; compiler errors remain visible |
| `diagnostics.solution_wide_analysis` | Includes closed F# and C# files in solution diagnostics; enabled by default |
| `diagnostics.project_filter` | Filters F# and C# workspace results by project name or project path relative to the selected solution; direct document pulls remain unfiltered |
| `diagnostics.min_severity` | Includes diagnostics at or above `error`, `warning`, `info` or `hint`; defaults to `hint` |
| `diagnostics.max_per_file` | Limits each file after severity filtering; `0` means unlimited |
| `server.debounce_ms` | After an edit, hover and navigation requests wait this many milliseconds before they reach a compiler, and end there if the next keystroke supersedes them; defaults to `150` and updates live |
| `diagnostics.refresh_debounce_ms` | Coalesces diagnostic refresh requests over this many milliseconds; defaults to `2000` and updates live |
| `diagnostics.auto_restore_on_open` | Restores missing or stale SDK assets and package files before opening a workspace; defaults to `true`. Changes apply on the next workspace open |
| `server.log_level` | Live-reloadable logging mode (`quiet`, `normal`/`info`, `verbose`, `trace`) or tracing filter; synced to both C# and F# sidecars |
| `analyzers.dead_code` | Enables SharpLsp's C# and F# dead-code analyzers |
| `analyzers.monorepo` | Treats unused public symbols as dead and reports them as errors |
| `profiler.max_concurrent_sessions` | Caps simultaneous profiler sessions |
| `nuget.vulnerabilities.*` | Maps NuGet advisory severities (`critical`, `high`, `moderate`, `low`) to `error`, `warning`, `information`, `hint`, or `none`; `enforce_in_build` fails `dotnet build` on error-mapped codes |

If `solution_path` is empty, SharpLsp uses workspace discovery. A workspace containing multiple solutions is ambiguous and may load none until you select one. If a configured path does not name a file, the server logs a warning and falls back to workspace discovery.

Disabling a language prevents its sidecar from starting. Syntax-only host behavior may still exist for C#, but semantic requests for the disabled language return no useful result.

## Accepted but Not Yet Applied

The following fields are parsed and retained for compatibility, but changing them does not currently change the named behavior:

- all `profiler.*` defaults except `max_concurrent_sessions`;
- `verify.*`, which applies to all registered proof systems at once (`verifiers` accepts registered system identifiers; `timeout_secs` must be positive; system-specific options live under `[verify.options.<id>]`). See [Formal Verification](/docs/formal-verification/).

For VS Code logging, `sharplsp.logging.level` mirrors `[server] log_level` live without a restart (`quiet`, `normal`/`info`, `verbose`, `trace`, or a tracing level). At the default `normal`/`info` level (`info,salsa=warn,lsp_profiler::process=warn`), the host keeps health-check pings, per-document events, per-request lines, and profiler process polling quiet at `debug`/`warn`; switch to `verbose` for per-request IPC and sidecar router logs or `trace` for Salsa internals. Profiler commands currently use their request defaults and write under `.sharplsp/profiles`.

## Telemetry Export

SharpLsp exports nothing by default. To see request timings in your own OpenTelemetry collector, set the standard variable in the environment the server starts in:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318
```

The server then sends request spans (`lsp.request`, `sidecar.request`) and metrics (`sharplsp.request.duration`, `sharplsp.requests`) over OTLP/HTTP. They carry method names, compiler names, outcomes and durations, never source text. The other standard `OTEL_*` variables (headers, timeout, export intervals) apply as usual.

## Common VS Code Settings

| Setting | Purpose |
|---|---|
| `sharplsp.logging.level` | Host log filter |
| `sharplsp.lspPath` | Trusted-workspace override for the server binary |
| `sharplsp.csharpSidecarPath` / `sharplsp.fsharpSidecarPath` | Trusted-workspace sidecar overrides |
| `sharplsp.server.extraArgs` | Extra trusted-workspace server arguments |
| `sharplsp.fsi.extraArgs` | Arguments passed after `dotnet fsi` |
| `sharplsp.inlayHints.parameterNames` | Reserved parameter-name hint toggle; not yet applied |
| `sharplsp.inlayHints.typeInference` | Reserved inferred-type hint toggle; not yet applied |
| `sharplsp.inlayHints.pipelineTypes` | Reserved F# pipeline hint toggle; not yet applied |
| `sharplsp.nuget.includePrerelease` | Include prerelease packages in search |
| `sharplsp.hotReload.onSave` | Trigger hot reload on save |
| `sharplsp.testLens.enabled` | Show test CodeLens actions |
| `sharplsp.solutionExplorer.autoReveal` | Follow the active editor in the tree |
| `sharplsp.solutionExplorer.nestNamespaces` | Nest namespaces on `.` in the tree, so `Serilog.Core` sits under `Serilog`; off shows one flat row per namespace |
| `sharplsp.templates.extensions` | Template file extensions that get C# features through `#line` directives (see Template Files) |
| `sharplsp.memberSortOrder.hierarchy` | The order of the criteria **Sort Members** groups by: accessibility, category, alphabetical |
| `sharplsp.memberSortOrder.accessibilityOrder` | Access-modifier priority for **Sort Members**, highest first |
| `sharplsp.memberSortOrder.categoryOrder` | Member-kind priority for **Sort Members**, highest first |
| `sharplsp.debug.netcoredbgPath` | Path to the netcoredbg executable; empty detects it |
| `sharplsp.trace.server` | Trace the LSP messages between VS Code and the server |
| `sharplsp.profiler.preset` | `default` uses the sample-rate settings; `quick` is 10 seconds at 100 Hz, `detailed` 60 seconds at 200 Hz, `longRunning` 50 Hz with no time limit |
| `sharplsp.profiler.palette` | Override profiler colors: `critical`, `hot`, `warm`, `memory`, `memoryHot`, `memoryWarm`, `memoryCool`, `leak`, `success` |

The three inlay-hint settings are registered and readable by the extension, but no production path currently uses them to filter returned hints. Changing them therefore has no effect yet.

## .editorconfig

Roslyn reads project and analyzer settings from `.editorconfig`, and F# SharpLsp analyzers (`SLSPF0101`–`SLSPF0103`) also evaluate `dotnet_diagnostic.<id>.severity` (including `root = true`, globs, and `none`). [Fix All & Rule Enforcement](/docs/fix-all/) updates `.editorconfig` through a lossless CST writer. SharpLsp does not run third-party analyzer packages merely because an `.editorconfig` severity exists; see [Diagnostics](/docs/diagnostics/) for the implemented sources.
