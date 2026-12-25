# SharpLsp Debugging Technical Specification `[DEBUG-SPEC]`

> 🔥 **Config yes, feature flags never.** Configuration that lets a user turn something **off** is fine. A flag that keeps **backwards compatibility or legacy behaviour** alive is burned with max prejudice, together with the code it guards: there is no backwards compatibility. **Legacy code is illegal, and so is building on it:** replace or delete it first. **"Experimental" is banned:** a feature works, or it does not go into the PR. **No half-baked features:** every workflow, UI included, must have its assertions, input permutations and tied proofs before it goes in. ([SHARPLSP-ARCHITECTURE-NO-FEATURE-FLAGS], [SHARPLSP-ARCHITECTURE-NO-EXPERIMENTAL], [SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])

## Mission `[DEBUG-MISSION]`

SharpLsp debugging MUST use redistributable open-source components, work through DAP in any editor, and provide the same specified behavior for C# and F#. The proprietary `vsdbg` binary MUST NOT be distributed or invoked.

## Debugger Adapter Selection `[DEBUG-ADAPTER]`

### Phase Four Adapter `[DEBUG-ADAPTER-NETCOREDBG]`

Phase Four uses the MIT-licensed netcoredbg adapter over DAP `1.71.0` on stdin/stdout, as released by SharpLsp's fork `Nimblesite/netcoredbg` (`3.2.0-1092-sharplsp.1`: upstream `3.2.0-1092` plus branch `sharplsp/dap-hot-reload`). The fork adds the `applyDeltas` request that upstream's DAP protocol lacks (upstream issue #220) and lets a step from a frame without sequence points fall back to the simple stepper; both changes are offered upstream (`src/build/netcoredbg/UPSTREAM-ISSUE.md`) and the fork retires when a pinned upstream release carries them. SharpLsp downloads the fork's release archive and never compiles the debugger ([DIST-DEBUGGER-BUNDLE]). Every unknown command answers `E_NOTIMPL`. Phase Five replaces it with the native SharpLsp Debug Sidecar in [DEBUG-ARCHITECTURE-SIDECAR].

### netcoredbg Gaps `[DEBUG-ADAPTER-GAPS]`

| Gap | Impact | Upstream Issue |
|---|---|---|
| `[DebuggerDisplay]` attribute not rendered | Variables panel shows raw object fields, not user-friendly display | SharpDbg comparison confirms absent |
| `[DebuggerTypeProxy]` not supported | Custom collection expansion (e.g., `Dictionary<K,V>`) broken | SharpDbg comparison confirms absent |
| `[DebuggerBrowsable]` not supported | All members displayed regardless of browse attribute | SharpDbg comparison confirms absent |
| No logical async call stack reconstruction | Physical stack only; `MoveNext` frames instead of logical `await` chain | Community pain point |
| Expression evaluator incomplete (LINQ, complex lambdas fail) | Watch window workflows break on real enterprise code | Long-standing limitation |
| No logpoints (tracepoints) | Cannot inject trace messages without pausing execution | No upstream issue tracked |
| No data breakpoints | Cannot break on field/property value changes | Not in roadmap |
| No return value display | Cannot inspect method return values on step-over | Not documented upstream |
| Attach to process: unreliable | `0x80070057` error; intermittent attach failures | Issue #205 |
| macOS ARM64: no official binaries | Requires building from source; no Samsung CI | No upstream commitment |
| musl/Alpine: SIGSEGV on startup | CoreCLR `EnsureStackSize` check overruns musl's fixed 1.5MB thread stack | Issue #201, dotnet/runtime#103741 |
| No parallel stacks data | Multi-threaded debugging crippled — can't visualize all thread stacks at once | Not documented |
| C# 12 primary constructor params not inspectable | Compiler-generated fields not mapped back to source syntax | Issue #203 |
| `Nullable<T>` expansion broken | `Nullable<Guid>` and similar value types cannot be expanded in debugger | Issue #213 |
| A `threads` request in flight when the debuggee resumes is refused ("The operation was canceled") | The Call Stack panel logs an error for a list one round trip away; the router asks again in its own name and answers the client's request with that reply | SharpLsp #508 |
| Output the debuggee wrote just before exiting can be dropped: the adapter stops reading stdout as soon as stderr ends, and discards what it read in the same pass | An `internalConsole` program that prints and returns can lose its last output; the bytes never leave the adapter, so the router cannot recover them | SharpLsp #758 |
| An `exceptionInfo` reply carries no `details.message` (`Exception thrown: 'System.ApplicationException' in <unknown module>`) and re-asking never fills it in | Exception panel shows the type without the message; the router evaluates `$exception.Message` in the stopped thread's top frame (`stackTrace`, then `evaluate` with that `frameId` and `context: "repl"`) and splices the result into `details.message` and the description, forwarding the original reply unchanged and logging the gap once when that fails | SharpLsp #496 |

SharpDbg `0.1.0-preview5` MAY replace a from-scratch Phase Five sidecar only after it gains lambda stepping and Source Link support and passes SharpLsp DAP acceptance tests. ICorDebug wrapper fixes SHOULD go upstream. SharpLsp MUST NOT patch or compile netcoredbg in its own tree: a fix lands as a reviewed commit on the `Nimblesite/netcoredbg` fork, is built and released by that repository's own workflow, is offered upstream, and the gap stays documented until a pinned release closes it.

## Architecture `[DEBUG-ARCHITECTURE]`

The current Phase Four factory and resolver in [`debug.ts`](../../src/editors/vscode/src/debug.ts) launch netcoredbg and are covered by [`debug-e2e.test.ts`](../../src/editors/vscode/src/test/suite/debug-e2e.test.ts). The target Rust `DapRouter` proxies netcoredbg or the Phase Five C# Debug Sidecar; both control CoreCLR through ICorDebug/DbgShim.

### Rust DapRouter `[DEBUG-ARCHITECTURE-ROUTER]`

Target `DapRouter` responsibilities:

- **Adapter lifecycle**: spawn and monitor netcoredbg or the Debug Sidecar; restart crashes with exponential backoff. A launched debuggee never outlives its adapter: when the adapter dies before ending it, the router ends the process that the adapter's DAP `process` event named with `startMethod: "launch"`. An attached process is never ended. A stop request is owed an end: once the editor sends `terminate` or `disconnect`, the adapter has `SHUTDOWN_DEADLINE_MS` (15s) to send `terminated` or exit. An adapter that answers the request and then does neither — netcoredbg wedges this way on the non-crash side of its terminate race — is treated exactly as a dead one: the child is signalled (SIGTERM, then SIGKILL if it lingers), the launched debuggee is ended — even when the stop was a `disconnect` that asked to keep it, because the invariant above is that a launched debuggee never outlives its adapter — the user is told on the debug console, and `terminated` is fired once so the session leaves the debug toolbar. The deadline is armed by the first stop request only, disarmed by `terminated`, by adapter death, or by a `restart`, `launch` or `attach` that retires the adapter it was owed by — a replaced adapter's death is ordered, not reported, so the debt must be cancelled where the new session begins — and it never fires for a session nobody asked to stop. A stop request is also owed an answer: when the adapter dies before answering a `terminate` or `disconnect`, the router answers it with success, because an adapter that is gone is the stopped state. netcoredbg on Windows exits by itself once its debuggee has ended, so the `disconnect` VS Code sends in reply to `terminated` can reach a process that never answers it; left unanswered, the editor held the dead session until its own disconnect timeout, a launch made meanwhile found that session still active, and a breakpoint edit reached an adapter that refused it. A stop request waits for the stop before it to be shown: VS Code focuses a stopped frame once its editor has opened without asking whether the session is still alive, so a session ended in between is focused after its end, and no later session in the window can take the debug toolbar back. From a `stopped` event until a frame of that session takes the focus, the router holds `terminate` and `disconnect` — and whatever the editor sends behind them — for at most `FOCUS_DEADLINE_MS` (1s). Nothing waits once the debuggee resumes or ends, when the stack walk yields no frame, or while another session's frame holds the focus, which VS Code then leaves there
- **DAP proxy**: forward messages between the editor and active adapter
- **Capability augmentation**: amend `initialize` responses for proxy-layer features
- **Logpoint emulation**: translates DAP `setBreakpoints` logpoint requests into conditional breakpoints that evaluate + log + continue (Phase 4)
- **Async stack enrichment**: post-processes `stackTrace` responses by reconstructing logical async frames using state-machine field analysis via the C# sidecar (Roslyn)
- **DebuggerDisplay emulation**: in Phase 4, queries the C# sidecar to evaluate `[DebuggerDisplay]` format strings and rewrites `variables` responses with user-friendly display values
- **Multi-session management**: track active sessions for multi-process/multi-project debugging
- **Hot Reload coordination**: integrate `dotnet watch` / `MetadataUpdater.ApplyUpdate`

### netcoredbg Integration (Phase Four) `[DEBUG-ARCHITECTURE-NETCOREDBG]`

- **Distribution**: [`debug.ts`](../../src/editors/vscode/src/debug.ts) resolves a configured path, the bundled platform archive from the fork release, a standard user install, or `PATH`
- **Version pinning**: [`src/build/netcoredbg/netcoredbg.lock.json`](../../src/build/netcoredbg/netcoredbg.lock.json) pins the fork release `3.2.0-1092-sharplsp.1` and each platform archive's SHA-256; upgrades require the debug end-to-end suite
- **Transport**: DAP over stdin/stdout; DapRouter opens the child process and pipes JSON-RPC
- **Launch modes**:
  - `launch`: spawn a new .NET process
  - `attach`: attach to an existing PID (known reliability issues; see [DEBUG-GAPS])
- **Platform matrix**:

| Platform | Source | Notes |
|---|---|---|
| Linux x64 | SharpLsp pinned source build | DAP hot reload enabled |
| Linux ARM64 | SharpLsp pinned source build on an ARM64 runner | DAP hot reload enabled |
| macOS ARM64 | SharpLsp pinned source build | DAP hot reload enabled |
| Windows x64 | SharpLsp pinned source build | DAP hot reload enabled |
| macOS x64 | User-configured/PATH fallback | No bundled build |
| Windows ARM64 | User-configured/PATH fallback | No bundled build |

### SharpLsp Debug Sidecar (Phase Five) `[DEBUG-ARCHITECTURE-SIDECAR]`

A Tier 4 C# process implements DAP and controls CoreCLR through ICorDebug:

- **Runtime**: C# sidecar targeting `net10.0`
- **Core dependency**: [`ClrDebug`](https://github.com/lordmilko/ClrDebug) v0.3.4+ MIT wrappers for ICorDebug COM interfaces; .NET 8+ uses source-generated COM interop
- **Bootstrap**: `Microsoft.Diagnostics.DbgShim` NuGet package (v9.0.661903+, MIT) for runtime discovery and ICorDebug bootstrapping
- **Protocol**: DAP over stdin/stdout, interchangeable with netcoredbg behind `DapRouter`
- **IPC with Rust host**: MessagePack over Unix socket / named pipe for side-channel requests (async stack analysis, expression compilation via Roslyn, DebuggerDisplay/TypeProxy evaluation)
- **Expression evaluation**: compile through the Tier 2 Roslyn sidecar and evaluate returned IL via `ICorDebugEval`
- **Async stack reconstruction**: traverse state-machine heap fields through `ICorDebugValue`
- **DebuggerDisplay/TypeProxy**: evaluate attribute formats in the debuggee context

## DAP Protocol `[DEBUG-PROTOCOL]`

SharpLsp targets **DAP specification version 1.71.0**.

### Key Capabilities `[DEBUG-PROTOCOL-CAPABILITIES]`

| Capability | Phase 4 | Phase 5 | Notes |
|---|---|---|---|
| `supportsConditionalBreakpoints` | Yes | Yes | C# expression condition |
| `supportsHitConditionalBreakpoints` | Yes | Yes | `>`, `>=`, `==`, `%` operators |
| `supportsLogPoints` | Yes (emulated) | Yes (native) | Phase 4: conditional bp + continue |
| `supportsEvaluateForHovers` | Yes | Yes | Expression evaluation in hover |
| `supportsSetVariable` | Yes | Yes | Modify variable values at breakpoint |
| `supportsRestartFrame` | No | Yes | Phase 5: `ICorDebugILFrame::SetIP` |
| `supportsStepBack` | No | No | P3 — post Phase 5; requires runtime support |
| `supportsExceptionOptions` | Yes | Yes | Filter by type, user code, etc. |
| `supportsDataBreakpoints` | No | Yes | Phase 5: field value polling / hardware watchpoints |
| `supportsReadMemoryRequest` | No | Yes | Phase 5: raw memory inspection |
| `supportsWriteMemoryRequest` | No | Yes | Phase 5: raw memory write |
| `supportsDisassembleRequest` | Partial | Yes | Phase 5: `ICorDebugCode::GetCode` → IL |
| `supportsTerminateRequest` | Yes | Yes | |
| `supportsRestartRequest` | Yes | Yes | |
| `supportsSingleThreadExecutionRequests` | No | Yes | Phase 5 |
| `supportsInstructionBreakpoints` | No | Yes | Phase 5: IL offset breakpoints |
| `supportsCompletionsRequest` | No | Yes | Phase 5: via Roslyn C# sidecar |
| `supportsVariableType` | Yes | Yes | |
| `supportsANSIStyling` | Yes | Yes | DAP 1.69+ terminal color output |
| `supportsGotoTargetsRequest` | Yes | Yes | Run to cursor via `goto` |
| `supportsLocationReference` | No | Yes | DAP 1.68+ location navigation |

## Feature Specification `[DEBUG-FEATURES]`

### Launch and Attach `[DEBUG-FEATURES-LAUNCH]`

| Feature | DAP Method | Priority | Notes |
|---|---|---|---|
| Launch .NET app (console, web, etc.) | `launch` | P1 | Pass args, env, cwd, program |
| Attach to running process by PID | `attach` | P1 | Known reliability issues in netcoredbg; fixed in Debug Sidecar |
| Attach to running process by name | `attach` (processName) | P2 | SharpLsp resolves name → PID |
| Remote attach via SSH tunnel | `attach` (remote) | P2 | SharpLsp manages SSH tunnel transparently |
| Launch with environment variables | `launch` (env) | P1 | |
| Launch with custom working directory | `launch` (cwd) | P1 | |
| Restart the same configuration | `restart` | P1 | Emulated by respawning netcoredbg. The outgoing adapter is retired with `disconnect` (`restart: true`) before any signal, so a launched debuggee is terminated and an attached one only detached; a restart never leaves the previous run behind |
| Launch browser for Blazor WASM | `launch` (browser) | P2 | Own debug type `sharplsp-blazorwasm`; hands the app to VS Code's built-in js-debug — [DEBUG-FEATURES-LAUNCH-BLAZOR-WASM] |
| Hot Reload enabled launch | `launch` (hotReload: true) | P2 | See [DEBUG-FEATURES-HOT-RELOAD] |
| Child process auto-attach | `launch` event | P2 | Phase 5: `ICorDebugManagedCallback::CreateProcess` |

**Launch configuration schema** (`launch.json` / inline config):

```json
{
  "type": "sharplsp-coreclr",
  "request": "launch",
  "program": "${workspaceFolder}/bin/Debug/net10.0/MyApp.dll",
  "args": [],
  "cwd": "${workspaceFolder}",
  "env": {},
  "stopAtEntry": false,
  "console": "integratedTerminal",
  "hotReload": false,
  "justMyCode": true,
  "requireExactSource": true,
  "symbolOptions": {
    "searchPaths": [],
    "searchMicrosoftSymbolServer": false
  }
}
```

**Attach configuration schema:**

```json
{
  "type": "sharplsp-coreclr",
  "request": "attach",
  "processId": "${command:pickProcess}",
  "justMyCode": true
}
```

**Stopping an attach session DETACHES.** The user did not start the process, so
ending the session must never end the process — killing it is data loss on any
long-running service the user merely attached to. VS Code's stop gesture sends
`disconnect` with `terminateDebuggee: true` whenever the adapter advertises
`supportTerminateDebuggee`, and netcoredbg honours it by killing the debuggee;
the router therefore rewrites every `disconnect` of an attach-mode session to
`terminateDebuggee: false` before forwarding it. A LAUNCH session's `disconnect`
passes through untouched — stopping a launched debuggee still terminates it.

### F5 with no launch.json `[DEBUG-FEATURES-LAUNCH-NOCONFIG]`

When the user presses F5 (or Ctrl/Cmd+F5) in a workspace with no `.vscode/launch.json`, VS Code calls `resolveDebugConfiguration` with a bare object built by `Object.create(null)`. `type`, `request` and `name` are **absent**, not empty strings. The `DebugConfiguration` TypeScript declaration marks them non-optional `string` and is wrong on this path, so the compiler cannot catch a `.length` dereference.

| Input the provider must accept | Meaning |
|---|---|
| `{}` | F5, no launch.json, debug |
| `{ noDebug: true }` | Ctrl/Cmd+F5, no launch.json — see [DEBUG-FEATURES-LAUNCH-NODEBUG] |
| `{ type: undefined, request: undefined, name: undefined }` | Same shape after JSON transport |
| `{ type: '', request: '', name: '' }` | Legacy shape; still accepted |

**Rules**

1. Detect "no configuration supplied" by **absence** (`!config.type && !config.request && !config.name`), never by `.length`. Dereferencing `.length` on an absent field throws `TypeError: Cannot read properties of undefined (reading 'length')`, which rejects the provider promise and surfaces as an error notification instead of a session.
2. The provider MUST NOT throw for any input, including a malformed `launchSettings.json`. A configuration it cannot service is reported by returning `undefined` (prevent the session, after showing a named message) or `null` (prevent the session and open `launch.json`).
3. Any returned configuration MUST carry a non-empty `type` and a `request` of exactly `launch` or `attach`. VS Code discards a returned config with a falsy `type` **silently** — no session, no error.
4. `resolveDebugConfiguration` MUST be **idempotent**. VS Code re-enters the resolve chain whenever the provider changes `config.type`, calling the provider a second time with the config it just produced. The second pass MUST return an equivalent configuration and MUST NOT duplicate `args` or re-apply profile values.
5. The synthesized configuration MUST target the document-derived program of [DEBUG-FEATURES-LAUNCH-TARGET] and MUST NOT reference a `preLaunchTask` type SharpLsp does not contribute — see [DEBUG-FEATURES-LAUNCH-BUILD].
6. **Chain position.** VS Code pipes each provider's RESULT into the next provider registered for the same debug type, in registration order. A provider registered *after* SharpLsp's — a test spy, or another extension — therefore observes the configuration SharpLsp has already filled in, never the bare `Object.create(null)` object; and by rule 3 that configuration always carries a non-empty `type` and a `request` of exactly `launch`. The absent-key shape is observable ONLY by calling `resolveDebugConfiguration` directly, which is where it MUST be asserted.

**Synthesized configuration**

```json
{
  "type": "sharplsp-coreclr",
  "request": "launch",
  "name": "Launch .NET Project",
  "program": "<resolved by [DEBUG-FEATURES-LAUNCH-TARGET]>",
  "cwd": "<project directory>",
  "console": "integratedTerminal",
  "justMyCode": true
}
```

Activation MUST NOT depend on `onStartupFinished` for this path: `onDebugResolve:sharplsp-coreclr` MUST be declared so the provider is registered before VS Code enters the resolve chain.

### Launch target resolution `[DEBUG-FEATURES-LAUNCH-TARGET]`

One resolver decides what F5, Ctrl/Cmd+F5, the editor context menu and the Solution Explorer all launch. There MUST NOT be a second, divergent walk.

**Resolution order**

| # | Source | Condition |
|---|---|---|
| 1 | Explicit `program` in the configuration | Always wins; never overwritten |
| 2 | Cone search from the active document's directory | An editor is open |
| 3 | Solution startup project | A `.sln`/`.slnx` is loaded and names one |
| 4 | The workspace folder's single runnable project | Exactly one candidate |
| 5 | Fail with a named message | Otherwise |

**Cone search** reuses [SCRIPT-CONE] verbatim. It walks from the document's directory toward the filesystem root and stops at the **first** of:

- a directory containing `*.sln`, `*.slnx`, `*.csproj` or `*.fsproj`;
- the workspace folder root supplied by the client;
- a directory containing `.git`;
- the filesystem root.

The walk MUST NOT escape the workspace folder. Comparing the current directory to the stop directory by string equality alone is insufficient: a start path outside the stop path never matches and the walk runs to `/`, potentially selecting an unrelated project from an ancestor directory. The boundary MUST be a containment test on normalized, real (symlink-resolved) paths, case-insensitive on Windows.

**Ambiguity**

| Situation | Required behaviour |
|---|---|
| Two or more runnable projects in the resolved directory | Prompt with a QuickPick listing project file names; cancelling starts nothing |
| Two or more runnable projects in the workspace, no active document | Prompt; cancelling starts nothing |
| Zero runnable projects | Exactly one warning: `No runnable .NET project or script found for the active document.` |
| Active document outside every workspace folder | Exactly one warning; MUST NOT silently fall back to `workspaceFolders[0]` |
| No active editor and no unambiguous startup project | Exactly one warning; MUST NOT start a session |

A **runnable project** is one whose build output is an executable assembly — an `OutputType` of `Exe` or `WinExe`, evidenced on disk by a `<name>.runtimeconfig.json` beside `<name>.dll`. A library MUST NOT be offered as a launch target.

### Build and output resolution before launch `[DEBUG-FEATURES-LAUNCH-BUILD]`

**Output path resolution**

The assembly path MUST come from MSBuild, never from a guessed directory layout:

```
dotnet msbuild <project> -getProperty:TargetPath -getProperty:TargetFramework -getProperty:OutputType
```

| Case | Requirement |
|---|---|
| Single-TFM project | `TargetPath` is authoritative |
| Multi-targeted project | Re-query with `-p:TargetFramework=<tfm>`; a bare `-getProperty:TargetPath` returns **empty** and exit 0 |
| Custom `AssemblyName` | Honoured — the file name is not the project name |
| Custom `OutputPath` / `BaseOutputPath` / `ArtifactsPath` | Honoured |
| `RuntimeIdentifier` set | Honoured — output gains a RID segment |
| Non-Debug configuration | Honoured |

A hardcoded TFM list (`net10.0`, `net9.0`, `net8.0`) with a fixed `bin/Debug/<tfm>/<basename>.dll` layout is non-conforming: it fails for `net7.0`, `netstandard`, custom output paths, custom assembly names and Release builds, and it returns a **non-existent path** as if it had succeeded.

**Output resolution is evidence-based and total.** Resolution yields either a
path that EXISTS on disk, or **nothing**. It MUST NOT yield a constructed path
that has not been observed.

| Project state | Resolved assembly | `cwd` |
|---|---|---|
| Built | The existing file MSBuild names | Project directory |
| Not built | **Absent** | Project directory |
| Built for a TFM other than the one requested | The existing file | Project directory |

`cwd` is always the project directory, whether or not an assembly exists — it
identifies the project, not its output. "Absent" is a first-class result meaning
*not built yet*; it is reported to the user with a named message per rule 3 and
never launched. A resolver that returns a plausible-looking path it never
verified is non-conforming even when that path would be correct after a build,
because callers cannot distinguish it from a real one.

**Multi-TFM selection**: prefer the TFM whose output already exists; if several exist, prompt; if none, use the first `TargetFrameworks` entry.

**Implicit build**

1. Launch and run MUST build first, and SharpLsp MUST perform that build itself — either in-process or through its own contributed `sharplsp-build` task. A configuration MUST NOT name a task type SharpLsp does not contribute: `dotnet: build` belongs to the proprietary Microsoft C# extension, and on a SharpLsp-only install VS Code fails the pre-launch step with a modal `Could not find the task 'dotnet: build'.` and does not start the session. When the resolver emits a `preLaunchTask` at all, its type MUST appear in `contributes.taskDefinitions`; emitting none and building in-process is equally conforming, and is preferred because the build then cannot be skipped by a user's `debug.onTaskErrors` setting.
2. `contributes.taskDefinitions` MUST declare `sharplsp-build` so the task is referenceable from `tasks.json` and from `preLaunchTask`.
3. After the build step the resolved `program` MUST exist on disk. If it does not, the session MUST NOT start; show `Build produced no output for <project>.`
4. The build MUST run **once**. Invoking a terminal build and a headless build for the same request is non-conforming: two MSBuild processes race on the same `obj/` lock files.
5. Every task SharpLsp dispatches — build, rebuild, clean, and the script runs of [DEBUG-FEATURES-LAUNCH-SCRIPT] — MUST use a `ProcessExecution`, never a `ShellExecution`. A project path containing a space or a shell metacharacter is one `argv` entry to a process and is re-parsed by the user's shell in a shell task; `C:\Program Files (x86)\…` is the ordinary case, not the exotic one. `ProcessExecution` also keeps `command` and `args` readable on the task itself, which is what makes a dispatched build observable at all.

### Run without debugging `[DEBUG-FEATURES-LAUNCH-NODEBUG]`

Ctrl/Cmd+F5 is `workbench.action.debug.start` invoked with `{ noDebug: true }`. VS Code stamps `noDebug` onto the configuration **before** the provider chain runs, so the provider observes `config.noDebug === true` and the value survives into `session.configuration.noDebug`.

| Surface | Required behaviour |
|---|---|
| Ctrl/Cmd+F5, no launch.json | Provider receives `{ noDebug: true }`; resolves exactly as F5 but the session runs without breakpoints |
| `sharplsp.runProgram` | Calls `startDebugging(folder, config, { noDebug: true })` — same resolved target as `sharplsp.debugProgram` |
| `sharplsp.debugProgram` | Calls `startDebugging(folder, config)`; the session's `noDebug` MUST NOT be `true` |

**Rules**

1. Run and debug MUST resolve the identical target. A user who can debug a project can run it, and vice versa.
2. Run MUST go through `vscode.debug.startDebugging` with `noDebug: true`, not a bare terminal, so that the session is observable, cancellable from the debug toolbar, and routed through [DEBUG-FEATURES-LAUNCH-OUTPUT]. Script targets are the sole exception — see [DEBUG-FEATURES-LAUNCH-SCRIPT].
3. `noDebug` is only ever **set** by VS Code, never cleared. Passing `{ noDebug: false }` over a configuration that already carries `noDebug: true` leaves it true; the provider MUST NOT rely on `noDebug: false` to mean "debug".
4. The return value of `startDebugging` MUST be observed. A `false` result means the session was refused; the user MUST be told, not left with a silent no-op.

### Single-file and script targets `[DEBUG-FEATURES-LAUNCH-SCRIPT]`

When [DEBUG-FEATURES-LAUNCH-TARGET]'s cone search finds no owning project, the document kind decides the run strategy per [SCRIPT-DETECT].

| Document kind | Run | Debug |
|---|---|---|
| `CSharpFileBasedApp` (`.cs`, no owning project) | `dotnet run --file <abs path>` | Supported: build with `dotnet build <abs path> --artifacts-path <dir>`, launch the `TargetPath` MSBuild reports for that build |
| `FSharpScript` (`.fsx`, `.fsscript`) | `dotnet fsi --exec <abs path>` | **Not supported** — named message |
| `CSharpScript` (`.csx`) | `dotnet-script <abs path>` when that tool resolves | **Not supported** — named message |
| `.csx` with no `dotnet-script` | Named message naming the missing tool | Same |
| `.fs` with no owning project | Named message — F# has no file-based-app model | Same |
| Any other language | Named message; no session, no task | Same |

**Rules**

1. Script and file-based runs MUST be dispatched as a `vscode.Task` with a `ShellExecution`/`ProcessExecution`, not by typing into a terminal. The command and arguments are then observable, the exit code is reported, and the run is cancellable.
2. The file-based-app command MUST be `dotnet run --file <abs path>`. The positional form `dotnet run <path>` is non-conforming: inside a directory that contains a project, `dotnet` runs **the project** and passes the path as an application argument, silently launching the wrong program.
3. `dotnet build <file>.cs` MUST be given an explicit `--artifacts-path`. The default output lands in a per-platform, SHA-256-keyed runfile cache whose location differs on Windows, macOS and Linux; an explicit path removes the platform split and gives the DAP `launch` request a stable `program`.
4. File-based output carries **no TFM segment** — unlike a project's `bin/Debug/<tfm>/` — and its layout is the SDK's: `bin/<configuration-lowercased>/<name>.dll` through SDK 10, `bin/<name>.cs/<configuration-lowercased>/<name>.dll` from SDK 11. The program launched MUST be the `TargetPath` the build reports (`-t:Build -getProperty:TargetPath`), never a path rebuilt from a layout.
5. `.fsx` debugging is refused, not attempted. `dotnet fsi` writes no assembly and no PDB to disk (the script image is loaded from a byte array, or emitted dynamically under `--multiemit-`), so there is no `program` a `launch` request could name.
6. Every unsupported combination produces exactly one user-visible message. A silent no-op is non-conforming.
7. `<app>.run.json` is a first-party launch-profile file for file-based apps and MUST be read alongside `Properties/launchSettings.json` — see [DEBUG-FEATURES-LAUNCH-PROFILES].

### launchSettings.json profiles `[DEBUG-FEATURES-LAUNCH-PROFILES]`

**Discovery**

| Target | Profile file |
|---|---|
| Project | `<project directory>/Properties/launchSettings.json` |
| File-based app | `<entry file directory>/<name>.run.json` |

The profile file belongs to the **resolved project**, not the workspace root. A resolver that only probes `<workspaceRoot>/Properties/launchSettings.json` silently drops every environment variable, argument and URL for the near-universal `src/App/App.csproj` layout.

**Discovery rules**

1. A workspace scan MUST enumerate profile **documents**, not the project files that own them. Deriving candidates from discovered `.csproj`/`.fsproj` files is non-conforming: it cannot see a directory holding `Properties/launchSettings.json` with no project beside it, and it cannot see a file-based app at all, which by definition has no project and keeps its profiles in a sibling `<name>.run.json`.
2. Both document shapes MUST be discovered by the same scan: `Properties/launchSettings.json` under any scanned directory, and any `*.run.json` file within one.
3. The scan is depth-bounded and MUST skip `bin`, `obj`, `node_modules`, `.git`, `.vs` and `artifacts`. The bound reaches the canonical `<root>/src/App/` layout without walking a large repository whole.
4. Where two documents declare the same profile name, the first found wins; a scan MUST NOT merge two same-named profiles into one.

**Mapping**

| Profile field | Configuration field | Rule |
|---|---|---|
| `commandLineArgs` | `args` | Shell-correct tokenization — see below |
| `environmentVariables` | `env` | Merged; an explicit `env` in the configuration wins per key |
| `applicationUrl` | `env.ASPNETCORE_URLS` | Verbatim, including the `;`-separated multi-URL form |
| `commandName: "Project"` | — | Eligible |
| `commandName: "Executable"`, `"IISExpress"`, other | — | Ignored for a project launch |
| `launchBrowser`, `launchUrl` | — | Out of scope; MUST NOT crash |

**Rules**

1. Arguments MUST be tokenized with a real shell-argument parser that honours quoting and escapes. `commandLineArgs.split(' ')` is non-conforming: `--name "John Smith"` becomes three broken tokens with embedded quote characters, so any profile containing a path with a space launches with the wrong `argv`.
2. Profiles apply only to `request: "launch"`. An `attach` configuration receives no `args` and no `env`.
3. When more than one `Project` profile exists, the user picks. Silently taking the first is non-conforming. The prompt MUST name profiles, offer every eligible profile exactly once, offer no ineligible profile, and be single-select.
4. Parsing MUST be total. `{"profiles": null}`, `{"profiles": "text"}`, `{"profiles": [1,2]}`, a truncated document and a missing file all yield **no profiles** and no exception. A type guard that checks only for the presence of a `profiles` key is unsound — it admits `null` and throws downstream in `Object.entries`.
5. A candidate path that exists but is not a launch-settings document MUST NOT abort the scan; the resolver continues to the next candidate.
6. Only an interactive launch may prompt. `resolveDebugConfiguration` — the user pressing F5 — MUST be free to ask; `provideDebugConfigurations`, which VS Code may call unprompted to populate a list, MUST NOT prompt and instead emits one configuration per eligible profile, each carrying its own `args` and `env`.

### Blazor WebAssembly launch `[DEBUG-FEATURES-LAUNCH-BLAZOR-WASM]`

A Blazor WebAssembly app is not an assembly netcoredbg can attach to: it runs in the
browser. SharpLsp therefore contributes a second debug type, `sharplsp-blazorwasm`, which
starts the app with `dotnet run` and hands it to VS Code's **built-in JavaScript debugger**
(js-debug, debug types `pwa-chrome` / `pwa-msedge`) through the DevServer's .NET debug proxy.
The pieces it relies on are public: `Microsoft.AspNetCore.Components.WebAssembly.DevServer`
(MIT, referenced by the `blazorwasm` template) and `app.UseWebAssemblyDebugging()`, both of
which serve `/_framework/debug/ws-proxy`.

**Launch configuration**

| Property | Type | Meaning |
|---|---|---|
| `project` | string | The `.csproj`/`.fsproj` to run. Omitted: the project is resolved per [DEBUG-FEATURES-LAUNCH-TARGET] |
| `launchProfile` | string | A `Properties/launchSettings.json` profile, by name |
| `browser` | `"chrome"` \| `"edge"` | Which js-debug type drives the session. Default `chrome` |
| `url` | string | The page to open. Omitted: the address the DevServer announces |
| `webRoot` | string | Where served URLs map onto source. Omitted: `<project>/wwwroot` |
| `timeout` | number | How long js-debug waits for the page. Default 30000 |

`required` MUST be empty: every field has a resolution rule.

**Rules**

1. The type MUST be a single value across `contributes.debuggers`, the constants module and this specification, and it MUST declare **no `languages`** — the F5 auto-pick for `csharp` and `fsharp` belongs to `sharplsp-coreclr` alone ([DEBUG-FEATURES-LAUNCH-DYNAMIC] rule 4). The type is reached from `launch.json`, from `configurationSnippets` and from the dynamic configuration list.
2. Both activation events — `onDebugResolve:sharplsp-blazorwasm` and `onDebugDynamicConfigurations:sharplsp-blazorwasm` — and both configuration-provider trigger kinds MUST be declared, and `initialConfigurations` and `configurationSnippets` MUST be present ([DEBUG-FEATURES-LAUNCH-DYNAMIC] rules 1–5).
3. Every attribute the resolver writes MUST be declared in `configurationAttributes`, and no attribute VS Code core injects MAY be re-declared ([DEBUG-FEATURES-LAUNCH-OUTPUT] rules 2 and 5).
4. `provideDebugConfigurations` MUST offer one configuration per Blazor WebAssembly project reachable from the folder, silently — the project's `Sdk` attribute read with an XML parser, never by matching text, because a commented-out `Sdk`, an `<Sdk>` item and a property whose value names the SDK are different facts that read the same.
5. The project MUST be the configuration's stated `project`, or the one [DEBUG-FEATURES-LAUNCH-TARGET] resolves; a stated project that does not exist MUST be refused by name.
6. The launch profile MUST be the one named, or the project's **sole** `Project` profile ([DEBUG-FEATURES-LAUNCH-PROFILES]); a name the project does not declare MUST be refused, naming the project, never silently ignored.
7. `launchSettings.json` parsing MUST carry the profile's `inspectUri` alongside its arguments, environment and URLs, from the one reader that already owns that document.
8. The app MUST be started as `dotnet run --project <project> [--launch-profile <profile>]` — an argv array handed to a process, never a shell command line.
9. The launch MUST wait for the `Now listening on: <url>` line the ASP.NET Core host logs and MUST take the FIRST http(s) address it announces. Only a line carrying that prefix announces an address; text that merely contains a URL does not. Output arriving in arbitrary chunks MUST be reassembled per line, and the whole launch MUST be bounded by a startup timeout whose message names the project.
10. `inspectUri` MUST be expanded from the listening address — `{wsProtocol}` to `ws` for http and `wss` for https, `{url.hostname}`, `{url.port}` — with a profile that states none defaulting to the `blazorwasm` template's pattern. `{browserInspectUri}` MUST be passed through untouched: js-debug owns it, and without an `inspectUri` no .NET breakpoint in a `.razor` file or a C# class can ever bind.
11. The browser session MUST be started with `vscode.debug.startDebugging`, as a `pwa-chrome`/`pwa-msedge` `launch` configuration carrying `url`, `inspectUri`, `webRoot` and `timeout`, and the provider MUST then answer `undefined` so VS Code starts no session for `sharplsp-blazorwasm` itself.
12. When the browser session ends the `dotnet run` process MUST be terminated, and only the tree that process started — the DevServer runs as its child, so signalling the parent alone leaves the port bound by a process nothing owns. A launch whose process died before the handoff completed MUST be refused rather than registered.
13. A second launch of the SAME project MUST stop the launch already running, so two DevServers never compete for one port, and an exit MUST un-register only the process that owns the entry.
14. Every `dotnet run` line MUST go to the SharpLsp channel logger, with structured context and no file contents or PII, through the same `dotnet` supervisor process control, locale pinning and whole-tree stop every other `dotnet` child uses.
15. The suite MUST prove it against a real app: a real `dotnet run`, the address the real DevServer announced, a real `GET <url>/_framework/debug` answering 200, and the process gone once the browser session ends. Only the browser session itself may be replaced, and only through the shipped seam.

### Debuggee output routing `[DEBUG-FEATURES-LAUNCH-OUTPUT]`

| `console` value | Destination |
|---|---|
| `internalConsole` | VS Code Debug Console; no terminal input |
| `integratedTerminal` | VS Code integrated terminal; stdin works — **default** |
| `externalTerminal` | OS terminal window |

**Rules**

1. `console` MUST be declared in `contributes.debuggers[].configurationAttributes.launch.properties` with those three values and a default of `integratedTerminal`. A console application that reads from stdin is unusable under `internalConsole`.
2. Every attribute the resolver writes MUST be declared in `configurationAttributes`. Writing `justMyCode` while leaving it undeclared makes `launch.json` IntelliSense flag a valid, extension-authored attribute as an error.
3. The launch schema declared in the manifest MUST match this specification's schema: `program`, `args`, `cwd`, `env`, `stopAtEntry`, `console`, `hotReload`, `justMyCode`, `requireExactSource`, `symbolOptions`, `exceptionPolicy`. The manifest's own `required` list MUST name only `program`. `exceptionPolicy` carries optional shared configuration overrides defined by [CONFIG-EDITOR-BRIDGE]; its properties inherit TOML settings instead of declaring editor defaults.
4. The attach schema MUST declare `processId`, `justMyCode`, and `exceptionPolicy`, and its own `required` list MUST name only `processId`. `processId` is a `["number", "string"]` union, not a number: attaching via `${command:pickProcess}` is the normal path and a number-only schema flags the picker's own substituted value as a schema error. `justMyCode` belongs on attach because the resolver writes `config.justMyCode ??= true` **before** it branches on the request kind, so an attach configuration receives it too — and rule 2 then requires the schema to declare it.
5. **VS Code core injects its own attributes into every debugger contribution it loads, and does so into `properties` as well as `required`.** Core owns `name`, `type`, `request`, `preLaunchTask`, `postDebugTask`, `presentation`, `internalConsoleOptions`, `debugServer`, `suppressMultipleSessionWarning` and `serverReadyAction`; `serverReadyAction` is merged into `launch` only, the rest into both request kinds. The manifest MUST NOT re-declare any of them — core overwrites the declaration, so a hand-rolled copy only misdescribes the attribute in `launch.json` IntelliSense. Because the injection is invisible in the source tree but present on `extension.packageJSON`, a conformance check MUST read the manifest **from disk** to assert what this repository authors, and assert the merge separately. Comparing the loaded `properties` against the authored list alone is a false failure.
6. The debug type MUST be a single value across the manifest, the constants module and this specification.
7. Stop MUST cancel a terminal launch even while its `runInTerminal` response is pending. Retire the empty adapter, answer `terminate`/`disconnect`, and announce `terminated` exactly once. A late response MUST NOT start a fallback launch or attach a replacement adapter. If it positively identifies a launch-owned debuggee, end that process; never signal a Windows terminal shell or an unrelated attach target.
8. Configuration received while replacing the adapter MUST wait for its `initialized` event and reach that adapter exactly once. The client MUST receive the first response to each pending configuration request; only responses to previously answered requests may be swallowed during replay. A replacement MUST NOT emit a second client-facing `initialized` event or send `configurationDone` twice.

### Dynamic and initial configurations `[DEBUG-FEATURES-LAUNCH-DYNAMIC]`

`DebugConfigurationProviderTriggerKind` selects **only** when `provideDebugConfigurations` is called; it never affects `resolveDebugConfiguration`.

| Trigger kind | Calls `provideDebugConfigurations` when | Required registration |
|---|---|---|
| `Initial` (1, the default) | VS Code generates a new `launch.json` | Registered |
| `Dynamic` (2) | The user opens "Show all automatic debug configurations" / "Select and Start Debugging" | Registered |

**Rules**

1. The provider MUST be registered for **both** trigger kinds. Registered for `Initial` alone, SharpLsp never appears in the dynamic launch dropdown, so the only way to run without a `launch.json` is the F5 auto-pick.
2. `onDebugDynamicConfigurations:sharplsp-coreclr` and `onDebugResolve:sharplsp-coreclr` MUST be declared as activation events, so the provider is discoverable **before** activation rather than relying on `onStartupFinished`.
3. `contributes.debuggers[].initialConfigurations` MUST be present. It supplies the generated `launch.json` body and makes the debugger a candidate in the "Select debugger" fallback list.
4. `contributes.debuggers[].languages` drives the F5 auto-pick and MUST list every language the debugger serves.
5. `configurationSnippets` MUST agree with the resolver's own defaults. A snippet naming a target framework the resolver does not prefer teaches users a path that will not resolve.
6. `provideDebugConfigurations` MUST resolve the launch target once per invocation, not once per profile.

### Run and debug commands and menus `[DEBUG-FEATURES-LAUNCH-CONTRIBUTIONS]`

| Command id | Title | Behaviour |
|---|---|---|
| `sharplsp.runProgram` | Run Without Debugging | [DEBUG-FEATURES-LAUNCH-NODEBUG] |
| `sharplsp.debugProgram` | Debug Program | [DEBUG-FEATURES-LAUNCH-NODEBUG] |

These ids supersede the `sharplsp.run` / `sharplsp.debug` names in [SE-ACTIONS-RUN-DEBUG]; that section is amended to match, keeping the `CMD_<NAME> = 'sharplsp.<camelCase>'` convention of the shipped `sharplsp.debugProgram`.

**Menu placement**

| Menu | Items | `when` | Group |
|---|---|---|---|
| `editor/title/run` | `sharplsp.runProgram`, `sharplsp.debugProgram` | `resourceLangId in sharplsp.runnableLangIds` | `navigation@1`, `navigation@2` |
| `editor/context` | `sharplsp.runProgram`, `sharplsp.debugProgram` | same | `navigation@1`, `navigation@2` |
| `view/item/context` | `sharplsp.runProgram`, `sharplsp.debugProgram` | `view == sharplsp.solutionExplorer && viewItem == project` | `3_run@1`, `3_run@2` |

`editor/title/run` is the "Run or Debug..." split button in the editor title bar — the surface C# Dev Kit and Python users reach for. VS Code core contributes nothing to it, so it is empty unless SharpLsp fills it; the highest-sorted item becomes the button's default action.

**Rules**

1. Both commands MUST be contributed in `contributes.commands` so they appear in the Command Palette.
2. Command ids MUST be referenced from the constants module, never as inline string literals at the registration site. A constant that names a command which is neither registered nor contributed is dead and MUST be removed.
3. Every command registered in code MUST be contributed in the manifest, and every contributed command MUST be registered.

### Breakpoints `[DEBUG-FEATURES-BREAKPOINTS]`

| Feature | DAP Method | Priority | Implementation |
|---|---|---|---|
| Line breakpoints | `setBreakpoints` | P1 | Native netcoredbg / Debug Sidecar `ICorDebugCode::CreateBreakpoint` |
| Function/method breakpoints | `setFunctionBreakpoints` | P1 | Native |
| Exception breakpoints (all / unhandled) | `setExceptionBreakpoints` | P1 | Native |
| Conditional breakpoints (C# expression) | `setBreakpoints` (condition) | P1 | netcoredbg T1/T2 expressions; Phase 5: full Roslyn eval |
| Hit-count breakpoints | `setBreakpoints` (hitCondition) | P1 | Native |
| Logpoints (tracepoints) | `setBreakpoints` (logMessage) | P1 | Emulated at DapRouter layer in Phase 4; native in Phase 5 |
| Data breakpoints (field value change) | `setDataBreakpoints` | P2 | Phase 5 only (Debug Sidecar) |
| Instruction breakpoints (IL offset) | `setInstructionBreakpoints` | P3 | Phase 5 only |

**Logpoint emulation (Phase 4):**

For Phase Four logpoints, `DapRouter` rewrites `setBreakpoints` requests containing `logMessage` as conditional breakpoints that:

1. Evaluates the interpolated log string (referencing frame-local variables)
2. Calls `System.Diagnostics.Debug.WriteLine(msg)` to emit the output
3. Returns `false` so execution is never paused

The debug output becomes a DAP `output` event. Hit conditions accept `>`, `>=`, `<`, `<=`, `==`, and `%`. Phase Five uses `ICorDebugBreakpoint`, immediate `ICorDebugEval`, and `ICorDebugProcess::Continue` without a visible pause.

### Breakpoint language contribution `[DEBUG-FEATURES-BREAKPOINTS-CONTRIBUTION]`

VS Code gates every breakpoint UI entry point — gutter click, gutter context menu, F9, conditional breakpoint, logpoint — on `canSetBreakpointsIn`, which consults the `contributes.breakpoints` set. With no entry for a language, and with the default `debug.allowBreakpointsEverywhere` of `false`, **breakpoints cannot be set in that language at all**.

```json
"breakpoints": [
  { "language": "csharp" },
  { "language": "fsharp" }
]
```

**Rules**

1. `contributes.breakpoints` MUST list `csharp` and `fsharp`. `contributes.debuggers[].languages` is a different contribution point and does not grant breakpoint permission.
2. The entries MUST be unconditional. A `when` clause tied to server state makes the breakpoint gutter appear and disappear as the language server cycles.
3. Without this contribution, F# breakpoints work only by accident — the built-in `ms-vscode.js-debug` extension happens to contribute `fsharp` — while C# breakpoints are impossible. That asymmetry inverts the project's F#-first commitment and is non-conforming.
4. `vscode.debug.addBreakpoints()` **bypasses** this gate, so a test that adds a breakpoint through the API and asserts `vscode.debug.breakpoints.length` passes while the product is broken. Conformance is asserted against the manifest contribution itself.

### Breakpoint verification timing `[DEBUG-FEATURES-BREAKPOINTS-VERIFY]`

A breakpoint set before its module is loaded CANNOT be verified synchronously.
DAP allows an adapter to answer `setBreakpoints` with `verified: false` and to
verify later by sending a `breakpoint` event once the module loads, and
netcoredbg does exactly that for breakpoints armed before launch — the common
case, because the user sets them and then presses F5.

| Signal | Meaning |
|---|---|
| `setBreakpoints` response, `verified: true` | Bound immediately; the module was already loaded |
| `setBreakpoints` response, `verified: false` | Not yet bound — **not** a failure |
| Later `breakpoint` event, `verified: true` | Bound now; this is the authoritative answer |
| No verification by the time the debuggee passes the line | Genuinely unbound |

Conformance is therefore asserted on the EFFECTIVE state — the response merged
with every subsequent `breakpoint` event — and ultimately on the debuggee
stopping where it was told to. Asserting `verified` on the response alone tests
the adapter's scheduling, not whether breakpoints work.

### Stepping `[DEBUG-FEATURES-STEPPING]`

| Feature | DAP Method | Priority |
|---|---|---|
| Step over | `next` | P1 |
| Step into | `stepIn` | P1 |
| Step out | `stepOut` | P1 |
| Step back (reverse) | `stepBack` | P3 — post Phase 5; requires runtime support |
| Restart frame | `restartFrame` | P2 — Phase 5 |
| Run to cursor (temporary breakpoint) | `goto` | P2 |
| Just My Code (skip non-user code) | launch config | P1 |
| Smart Step Into (F# pipelines) | `stepIn` (targetId) | P2 — Phase 5 |

With `justMyCode: true`, Phase Five excludes methods/types marked `[DebuggerNonUserCode]`, `[DebuggerHidden]`, or `[GeneratedCode]`, matching vsdbg.

For F# lines with multiple calls, Phase Five returns FCS-derived DAP `stepIn` targets keyed by `targetId`.

### Call Stack `[DEBUG-FEATURES-STACK]`

| Feature | DAP Method | Priority | Notes |
|---|---|---|---|
| Call stack display | `stackTrace` | P1 | Physical frames |
| Logical async call stack | `stackTrace` (enriched) | P1 | DapRouter + Roslyn reconstruction ([DEBUG-FEATURES-STACK-ASYNC]) |
| Navigate to source from frame | `source` | P1 | |
| Load symbols on demand | — | P2 | PDB loading, symbol server |
| Decompiled source navigation | — | P2 | ICSharpCode.Decompiler in C# sidecar |
| Parallel Stacks data | custom `sharplsp/parallelStacks` | P2 | Phase 5: enumerate all thread stacks |

#### Async Call Stack Reconstruction `[DEBUG-FEATURES-STACK-ASYNC]`

netcoredbg reports physical `MoveNext` frames. `DapRouter` and the C# sidecar reconstruct the logical chain:

1. On `stopped`, request `stackTrace` and find types matching `<MethodName>d__N`.
2. Send each type and its frame-local `this` address to the C# sidecar.
3. Resolve the type with Roslyn; read `<>1__state`, `<>4__this`, and continuation fields through `ICorDebugObjectValue::GetFieldValue`.
4. Follow `_continuation`/`MoveNextRunner` from `AsyncTaskMethodBuilder._builder`.
5. Inject the logical frames before forwarding `stackTrace`.

If compiler-generated fields cannot be resolved, the response retains the physical stack unchanged. A stop's logical stack is cached only once its reconstruction settles. A walk that threw, that was refused a read, or that did not find the paused activation in the registry is retried by the next `stackTrace`, so one transient adapter failure never pins the physical stack for the rest of the stop (GitHub #519).

Phase Four performs steps 2–5 through netcoredbg itself ([`dap-async-chain.ts`](../../src/editors/vscode/src/dap-async-chain.ts)). `DapRouter` sets `Task.s_asyncDebuggingEnabled` at the entry stop, so every suspended builder box registers in `Task.s_currentActiveTasks`. The router then follows each box's `m_continuationObject` to the box that awaits it. Every hop (`Action._target`, `ContinuationWrapper._continuation`, `AwaitTaskContinuation.m_action`) is a field read by `evaluate`, never a `variables` expansion. netcoredbg runs an expanded object's property getters as func-evals inside the stopped debuggee, and a getter deadlocked on a runtime lock costs the 5 s evaluation timeout and the chain. A refused hop is read once more, because a stalled evaluation frees the lock it waited on when it times out. Refused again, it cuts the chain, and the router still stitches the physical stacks. Only a continuation that carries no box ends the chain.

Phase Five reads continuation chains directly through `ICorDebugProcess::ReadMemory`, without a Roslyn compilation model.

### Variables and Inspection `[DEBUG-FEATURES-VARIABLES]`

| Feature | DAP Method | Priority |
|---|---|---|
| Local variables | `variables` | P1 |
| Function arguments | `variables` | P1 |
| `this` / instance members | `variables` | P1 |
| Static fields | `variables` | P1 |
| Collection/array expansion | `variables` (structured) | P1 |
| `[DebuggerDisplay]` attribute rendering | `variables` | P1 |
| `[DebuggerTypeProxy]` expansion | `variables` | P2 |
| `[DebuggerBrowsable]` attribute | `variables` | P2 |
| Modify variable value at runtime | `setVariable` | P1 |
| Hover expression evaluation | `evaluate` (hover) | P1 |
| Watch window evaluation | `evaluate` (watch) | P1 |
| Immediate window / REPL | `evaluate` (repl) | P2 |
| Return value display on step-over | custom scope | P2 — Phase 5 |
| Raw memory view | `readMemory` / `writeMemory` | P3 — Phase 5 |
| F# discriminated union inspection | `variables` | P1 |
| F# record/tuple inspection | `variables` | P1 |

**DebuggerDisplay emulation (Phase 4):**

For Phase Four, `DapRouter` asks the C# sidecar to evaluate `[DebuggerDisplay]` formats against the frame and replaces the `variables` response's default `toString()` value. Failure falls back to the raw class name.

**Expression evaluation quality tiers:**

| Tier | Scenario | Phase 4 (netcoredbg) | Phase 5 (Debug Sidecar) |
|---|---|---|---|
| T1 | Simple field/property access | Works | Works |
| T1 | Arithmetic, string concat | Works | Works |
| T1 | Null checks, type casts | Works | Works |
| T2 | Method calls on locals | Works | Works |
| T2 | Extension methods | Partial | Works |
| T3 | LINQ queries on live objects | Fails | Works (Roslyn → ICorDebugEval) |
| T3 | Multi-statement lambdas | Fails | Works |
| T3 | Generic type inference in expressions | Fails | Works |
| T3 | `dynamic` type evaluation | Fails | Partial |

For T3, the Debug Sidecar loads C#-sidecar `CSharpScriptCompilation` output into the debuggee and evaluates it through `ICorDebugEval`.

### Exception Handling `[DEBUG-FEATURES-EXCEPTIONS]`

Shared exception policy is resolved by the LSP from `sharplsp.toml`; see
[CONFIG-DEBUG-EXCEPTIONS](CONFIGURATION-SPEC.md#exceptions-config-debug-exceptions)
for break modes, excluded types and presentation at the user-code boundary.

| Feature | Priority |
|---|---|
| Break on all CLR exceptions | P1 |
| Break on unhandled exceptions only | P1 |
| Break on specific exception types (include/exclude filter) | P1 |
| Break on exceptions from user code only | P1 |
| Exception info panel (type, message, stack) | P1 |
| Inner exception chain traversal | P2 |
| Exception conditions (break only if message matches) | P2 — Phase 5 |

Configuration via `setExceptionBreakpoints` with `filterOptions` and `exceptionOptions` per the DAP 1.71.0 specification. An unhandled exception always breaks, whatever the filters say: there is nothing after it to continue to.

### Hot Reload During Debug `[DEBUG-FEATURES-HOT-RELOAD]`

SharpLsp uses cross-platform `.NET Hot Reload` (`MetadataUpdater.ApplyUpdate`, .NET 6+) exclusively. It MUST NOT run alongside debugger-based Edit and Continue; no open-source client currently generates `ICorDebugModule2::ApplyChanges` deltas for Linux/macOS (netcoredbg #214).

**Architecture:**

1. During an active session, the VFS detects a save.
2. Roslyn `WatchHotReloadService` produces metadata, IL, and PDB deltas.
3. `DapRouter` applies them through DAP `evaluate` injection in Phase Four or directly in Phase Five.
4. Subsequent calls use the new IL without interrupting the session.
5. Unsupported rude edits report the reason and prompt a restart.

**Supported hot reload edits:**

| Edit Type | Supported |
|---|---|
| Method body change | Yes |
| Add new method to existing type | Yes (.NET 8+) |
| Add new static field | Yes (.NET 8+) |
| Add new class (non-generic) | Yes (.NET 8+) |
| Change method signature | No — requires restart |
| Add/remove generic type parameter | No — requires restart |
| Modify lambda captured variables | No — requires restart |
| Change inheritance hierarchy | No — requires restart |

### Multi-Process and Multi-Project Debugging `[DEBUG-FEATURES-MULTIPROCESS]`

| Feature | Priority |
|---|---|
| Multiple simultaneous debug sessions | P2 |
| Automatic child process attach | P2 |
| Microservices compound launch | P2 |
| Docker container attach | P2 |
| WSL process attach (Windows) | P3 |

`DapRouter` indexes independent adapter processes by session ID. Session-prefixed DAP messages multiplex them; compound configs start multiple named sessions.

### Remote Debugging `[DEBUG-FEATURES-REMOTE]`

SharpLsp creates the SSH tunnel; DapRouter connects to its local forwarded socket.

| Step | Action |
|---|---|
| 1 | SharpLsp SSH's to remote host, uploads netcoredbg or Debug Sidecar binary |
| 2 | SharpLsp starts the adapter on the remote host listening on a local port |
| 3 | SharpLsp creates an SSH local port-forward for that port |
| 4 | DapRouter connects to the local end of the tunnel |
| 5 | Source files are mapped from remote paths to local paths via `sourceFileMap` config |

**Remote attach configuration:**

```json
{
  "type": "sharplsp-coreclr",
  "request": "attach",
  "processId": 1234,
  "remote": {
    "host": "prod-server.example.com",
    "port": 22,
    "user": "deploy"
  },
  "sourceFileMap": {
    "/app": "${workspaceFolder}"
  }
}
```

### Test Debugging `[DEBUG-FEATURES-TESTS]`

| Feature | Protocol | Priority |
|---|---|---|
| Debug individual test | DAP + `sharplsp/testDebug` | P1 |
| Debug test with args/env override | DAP + `sharplsp/testDebug` | P2 |
| Breakpoints inside test methods | Standard line breakpoints | P1 |
| Just My Code in test context | launch config | P1 |
| Debug entire test class/suite | DAP + `sharplsp/testDebug` | P2 |
| Expecto/FsCheck test debugging | DAP + `sharplsp/testDebug` | P1 (F# parity) |

For test debugging, SharpLsp sets `VSTEST_HOST_DEBUG=1` and attaches to the waiting `testhost.exe`/`dotnet-testhost` child, not the parent `dotnet test` process.

**Rules**

1. The debugger MUST resume the `Debugger.Break()` a `VSTEST_HOST_DEBUG` test host issues the moment it observes an attach, so the first stop the user sees is their own breakpoint rather than VSTest's wait loop.
2. The Debug gesture MUST NOT report the attach settled until the session is **armed**: `configurationDone` has been ANSWERED by the adapter and every breakpoint it accepted has bound. `startDebugging` resolving means the session EXISTS — breakpoints are still in flight — and even the `configurationDone` REQUEST precedes the adapter finishing the attach. A waiting test host has not loaded the test assembly when the attach lands, so every breakpoint in the user's own test starts out `verified: false` and binds later by a `breakpoint` event ([DEBUG-FEATURES-BREAKPOINTS-VERIFY]). Reporting "attached" before that is the Debug press that ends in silence.
3. A run with NO breakpoints armed is armed as soon as `configurationDone` is answered; there is nothing to bind, and the run must still proceed to completion.
4. Stopping any Test Explorer debug session MUST cancel its owning test invocation and terminate every test host SharpLsp started for that invocation, including other frameworks waiting for attachment. Its runner and output terminal MUST finish. Natural host completion may advance to another framework, and restarting a session does not cancel the invocation. Neither runner may retry a STOPPED or crashed debug invocation unfiltered: a stopped host is not a rejected filter, and retrying would start another waiting host after Stop. Only an adapter's own refusal of the filter earns a debug invocation its retry ([TEST-FILTER-ESCAPE]), and a session SharpLsp detaches from an MTP test host controller is no Stop ([TEST-MTP-DEBUG]). This owned-host attach is distinct from attaching to an existing user process: stopping an ordinary attach MUST only detach, leaving that process alive.
5. Aborting the invocation — cancelling the run or closing its terminal — MUST end every debug session SharpLsp opened for it, including one whose attach completes after the abort, at any point until the run settles: attaching does not disarm the cancel gesture. The adapter is not relied on to notice that its host is gone.
6. An adapter's refused filter runs the selection again in a second invocation ([TEST-FILTER-ESCAPE]), whose host waits like the first. When an invocation starts, every session SharpLsp opened for an earlier one of the same run MUST have ended before the new host is attached, and ending it is no Stop.

### Diagnostic Tools Integration `[DEBUG-FEATURES-DIAGNOSTICS]`

SharpLsp exposes dotnet/diagnostics `9.0.661903+` tools through DAP custom messages:

| Feature | Tool | DAP Integration | Priority |
|---|---|---|---|
| CPU sampling profiler | `dotnet-trace` (EventPipe) | `sharplsp/profileStart` custom event | P2 |
| Memory allocation profiler | `dotnet-gcdump` + `dotnet-trace` | `sharplsp/heapSnapshot` custom event | P2 |
| GC heap snapshot | `dotnet-gcdump` | `sharplsp/gcDump` custom event | P2 |
| Live counters (CPU, GC, requests/sec) | `dotnet-counters` | `sharplsp/counters` streaming event | P2 |
| Process dump on crash | `dotnet-dump` | Auto-triggered on unhandled exception | P3 |
| Dump analysis | `dotnet-dump analyze` + SOS | `sharplsp/analyzeDump` custom request | P3 |

The editor presents these events in a diagnostics panel. See [`PROFILER-SPEC.md`](PROFILER-SPEC.md) for profiling behavior.

`Microsoft.Diagnostics.NETCore.Client` ships musl/Alpine builds, so diagnostic tools MUST remain available there even when netcoredbg cannot start.

## F# Behavior `[DEBUG-FSHARP]`

### Compiler PDB Gaps `[DEBUG-FSHARP-PDB]`

The F# compiler does not emit the following PDB tables that debuggers rely on:

| Missing Table | Impact | Upstream Issue |
|---|---|---|
| `StateMachineMethod` | Step-into `task {}` requires two Step Into presses; debugger cannot map `MoveNext` to source cleanly | dotnet/fsharp#12000 (open) |
| `StateMachineHoistedLocalScopes` | Hoisted local variables in async/task state machines lack scope info | Tracked alongside above |
| `LocalConstants` | Constant values not in PDB | Minor impact |
| `DynamicLocalVariables` | Dynamic-typed locals lose type info | Minor impact |

**SharpLsp's approach:**

- Phase 4: implement heuristic PDB mapping for F# state machines via FCS sidecar symbol analysis
- Phase 5: contribute `StateMachineMethod` table emission to dotnet/fsharp; until accepted, maintain SharpLsp-local patch or workaround

### Computation Expression Stepping `[DEBUG-FSHARP-STEPPING]`

F# `async { }` desugars into CPS (continuation-passing style) library calls. Stepping behavior reflects the desugared form, not the source. This is documented as a known limitation.

`task { }` resumable state machines use the C# reconstruction algorithm with F#-specific generated-name matching. Legacy CPS-based `async { }` reconstruction is best-effort and retains the physical stack when its continuation chain cannot be followed. Internal SharpLsp debug tests SHOULD prefer `task { }`.

**Smart Step Into (Phase 5)**: Uses DAP `stepIn` with `targetId` to let users choose which function to step into when F# pipelines or function composition calls multiple functions on one line.

### Discriminated Union Inspection `[DEBUG-FSHARP-UNIONS]`

DUs compile to class hierarchies. Without F# semantic knowledge, a variable `Some 42` displays as ``FSharpOption`1 { Tag = 1, Value = 42 }`` instead of `Some(42)`.

SharpLsp addresses this in three layers:

1. **Phase 4 DapRouter**: queries FCS sidecar for DU type metadata; rewrites `variables` response display values to F# syntax
2. **Phase 5 Debug Sidecar**: native DU-aware `variables` formatting via FCS sidecar channel
3. **Longer term**: contribute `[DebuggerDisplay]` attribute emission in F# compiler for DU cases

### Mailbox Processor Inspection `[DEBUG-FSHARP-MAILBOX]`

For `MailboxProcessor<'Msg>`, SharpLsp exposes:

- Current message queue depth as a pseudo-variable in the variables panel (Phase 5)
- Ability to inspect pending messages (Phase 5, best-effort)

### Expression Evaluation `[DEBUG-FSHARP-EVALUATION]`

- Phase 4: limited to T1/T2 tier (same as C#; F# syntax not supported — user must use compiled IL names)
- Phase 5: route `evaluate` requests to FCS sidecar for F# expression compilation, then evaluate via `ICorDebugEval`

## Gap Closure `[DEBUG-GAPS]`

| Area | Phase Four | Phase Five or later |
|---|---|---|
| Function-breakpoint stop reason | netcoredbg reports `reason: "breakpoint"` for a function breakpoint, not the DAP `"function breakpoint"`. Callers MUST accept either and identify the kind from the breakpoint that bound, not from the reason string | Report the DAP-specified reason |
| Lazy breakpoint verification | Breakpoints armed before launch verify by a later `breakpoint` event; see [DEBUG-FEATURES-BREAKPOINTS-VERIFY] | Verify synchronously where the module is already loaded |
| Async stacks | Best-effort DapRouter and C# sidecar enrichment per [DEBUG-FEATURES-STACK-ASYNC] | Direct continuation traversal |
| Expression evaluation | netcoredbg T1/T2 | Roslyn `ScriptingWorkspace` to `ICorDebugEval` |
| Debugger attributes | DapRouter emulates `[DebuggerDisplay]` | Native `[DebuggerDisplay]`, `[DebuggerTypeProxy]`, and `[DebuggerBrowsable]` |
| Attach error `0x80070057` | Retry with exponential backoff and contribute issue #205 upstream | Race-free `DbgShim.RegisterForRuntimeStartup` |
| Windows attach stacks | PID/name attach can pause a process without inspectable managed frames; track [#438](https://github.com/Nimblesite/SharpLsp/issues/438). The two stack-inspection cases remain pending when this condition occurs | Walk managed frames in already-running processes |
| macOS ARM64 | CI-built `darwin-arm64` netcoredbg | Managed sidecar |
| musl/Alpine SIGSEGV | CI build patches stack-size pre-reservation; track dotnet/runtime#103741 | Keep the patch while the wrapped C++ ICorDebug shim remains affected |
| Logpoints | DapRouter evaluate/log/continue emulation | Native zero-visible-pause implementation |
| Cross-platform EnC | Use `MetadataUpdater.ApplyUpdate` Hot Reload | Classic EnC remains out of scope until an open-source delta generator exists |
| Return values | Unavailable | `ICorDebugILFrame::GetReturnValueForILOffset` exposed in a `Return Value` scope with DAP `returnValue` presentation hint |
| Data breakpoints | Unavailable | Field polling on `StepComplete`, or hardware watchpoints where available |
| F# PDB tables | FCS heuristics | Contribute missing tables to dotnet/fsharp and retain fallback heuristics |

## Security Considerations `[DEBUG-SECURITY]`

- The debug adapter runs as the same user as the target process; SharpLsp does not elevate privileges
- Remote debugging SSH keys are user-managed; SharpLsp does not store credentials
- Process attach is guarded by OS-level ptrace permissions (Linux) and entitlement checks (macOS)
- SharpLsp does not accept debug adapter connections from network interfaces (local sockets only)
- `dotnet-dump` output may contain sensitive heap data; SharpLsp stores dumps in user-specified paths only
- `ICorDebugEval` expression evaluation executes arbitrary code in the debuggee — scope is limited to the current debug session; no cross-session execution

## Performance Targets `[DEBUG-PERFORMANCE]`

| Metric | Target |
|---|---|
| Time from F5 to first breakpoint hit (cold) | <5s |
| Time from F5 to first breakpoint hit (warm) | <2s |
| Step latency (step over / step in / step out) | <200ms p95 |
| Variable panel population after stop | <300ms p95 |
| Conditional breakpoint expression evaluation | <100ms per evaluation |
| Logpoint output latency (Phase 4 emulated) | <200ms |
| Logpoint output latency (Phase 5 native) | <50ms |
| Hot Reload apply latency | <1s from save |
| Async stack reconstruction latency | <150ms |
| Attach to running process | <3s |
| DapRouter proxy overhead (added latency) | <5ms per message |

## Dependencies `[DEBUG-DEPENDENCIES]`

| Dependency | Version | License | Use |
|---|---|---|---|
| [netcoredbg](https://github.com/Samsung/netcoredbg) via the [Nimblesite fork](https://github.com/Nimblesite/netcoredbg) | 3.2.0-1092-sharplsp.1 | MIT | Phase 4 debug adapter |
| [ClrDebug](https://github.com/lordmilko/ClrDebug) | 0.3.4+ | MIT | Phase 5 managed ICorDebug wrapper |
| [Microsoft.Diagnostics.DbgShim](https://www.nuget.org/packages/Microsoft.Diagnostics.DbgShim) | 9.0.661903+ | MIT | DbgShim for runtime discovery |
| [Microsoft.Diagnostics.NETCore.Client](https://www.nuget.org/packages/Microsoft.Diagnostics.NETCore.Client) | 9.0.661903+ | MIT | EventPipe / diagnostics IPC |
| [Microsoft.CodeAnalysis.CSharp.Scripting](https://www.nuget.org/packages/Microsoft.CodeAnalysis.CSharp.Scripting) | 5.6.0 | MIT | Expression compilation; keep aligned with `src/Directory.Build.props` |
| [FSharp.Compiler.Service](https://www.nuget.org/packages/FSharp.Compiler.Service) | 43.12+ | MIT | F# expression compilation + DU analysis |
| DAP specification | 1.71.0 | CC-BY 4.0 | Protocol reference |

## Reference Documents `[DEBUG-REFERENCES]`

- [Debug Adapter Protocol Specification 1.71.0](https://microsoft.github.io/debug-adapter-protocol/specification)
- [Samsung/netcoredbg — GitHub](https://github.com/Samsung/netcoredbg)
- [ClrDebug — Managed ICorDebug Wrappers](https://github.com/lordmilko/ClrDebug)
- [SharpDbg — C# DAP Debugger](https://github.com/MattParkerDev/sharpdbg)
- [ICorDebug Interface — Microsoft Learn](https://learn.microsoft.com/en-us/dotnet/core/unmanaged-api/debugging/icordebug/icordebug-interface)
- [Microsoft.Diagnostics.DbgShim NuGet](https://www.nuget.org/packages/Microsoft.Diagnostics.DbgShim/)
- [.NET Hot Reload — MetadataUpdater](https://learn.microsoft.com/en-us/dotnet/api/system.reflection.metadata.metadataupdater)
- [dotnet/diagnostics — GitHub](https://github.com/dotnet/diagnostics)
- [F# Debug Emit Guide](https://fsharp.github.io/fsharp-compiler-docs/debug-emit.html)
- [dotnet/fsharp#12000 — StateMachineMethod PDB table](https://github.com/dotnet/fsharp/issues/12000)
- [dotnet/runtime#103741 — musl SIGSEGV in netcoredbg](https://github.com/dotnet/runtime/issues/103741)
- [dotnet/runtime#12409 — Linux EnC support (closed)](https://github.com/dotnet/runtime/issues/12409)
- [Samsung/netcoredbg#214 — Cross-platform EnC](https://github.com/Samsung/netcoredbg/issues/214)
- [SHARPLSP-SPEC.md](./SHARPLSP-SPEC.md) — parent specification
- [PROFILER-SPEC.md](./PROFILER-SPEC.md) — performance profiling specification
