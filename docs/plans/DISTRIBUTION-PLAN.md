# Distribution Implementation Plan

Implementation plan for [DISTRIBUTION-SPEC.md](../specs/DISTRIBUTION-SPEC.md).

## Dependency refresh

- [x] Merge lspkit dependency PRs #5 and #6 and advance the public submodule pin.
- [x] Align the VS Code SDK and minimum editor at 1.140.0 [DIST-VSIX-MODEL].
- [x] Refresh compatible dependencies, retaining the SDK/Roslyn pairing and net10.0-compatible MSBuild assemblies.
- [x] Align CI on Deslop 0.38.0's counted clone types; verify the 6.9% local ratchet reports the same 6.7987% on macOS and Linux [DIST-CI-DESLOP].
- [x] Resolve sidecar symlink identities while preserving protocol paths; canonicalize generated temp paths and use portable Unix socket byte limits [SHARPLSP-ARCHITECTURE-PATHS] (#347).
- [x] Verify 59 real-editor checks on VS Code 1.140.0 and package the production VSIX.
- [x] Verify locally available checks and prepare the dependency-upgrade PR; validate editor gestures on headless CI when the macOS desktop is locked.

## Context — why this plan was reopened (2026-04-30)

The v0.1.0 GitHub release shipped framework-dependent sidecars (`dotnet publish --no-self-contained`, target `net10.0`) without any mechanism to acquire .NET 10 on the user's machine. On any host that doesn't already have .NET 10 installed, the apphost exits with code 150 ("You must install or update .NET") and Shipwright's startup probe reports `version check failed... no resolved source` — a useless diagnostic. The previous spec demanded the extension "MUST crash with a clear error" if .NET 10 was missing, which is the wrong UX.

This rev replaces that stance with delegation to Microsoft's `ms-dotnettools.vscode-dotnet-runtime` extension (the .NET Install Tool) — the same mechanism C# Dev Kit, the C# extension, .NET MAUI, Unity, CMake, and Bicep use. SharpLsp acquires .NET 10 silently on activation while showing a non-interactive progress notification + status-bar spinner. The user is informed but never asked to do anything. See [DIST-RUNTIME-ACQUIRE](../specs/DISTRIBUTION-SPEC.md) and [DIST-FORBIDDEN](../specs/DISTRIBUTION-SPEC.md).

## TODO Checklist — .NET Install Tool integration (priority)

### VS Code extension wiring

- [x] Add `"extensionDependencies": ["ms-dotnettools.vscode-dotnet-runtime"]` to [src/editors/vscode/package.json](../../src/editors/vscode/package.json) (insert after the `engines` block, around line 11)
- [x] Create new file `src/editors/vscode/src/dotnetRuntime.ts` exporting `acquireDotnet10(log, statusBar): Promise<string>` returning the path to `dotnet` / `dotnet.exe`
- [x] In `dotnetRuntime.ts`, first call `dotnet.findPath` with `{ acquireContext: { version: '10.0', mode: 'runtime', requestingExtensionId: 'nimblesite.sharplsp' }, versionSpecRequirement: 'greater_than_or_equal' }` — if it returns a path, skip acquisition
- [x] Otherwise call `dotnet.acquire` with `{ version: '10.0', mode: 'runtime', requestingExtensionId: 'nimblesite.sharplsp' }`
- [x] Wrap the call in `vscode.window.withProgress({ location: vscode.window.ProgressLocation.Notification, title: 'SharpLsp: Installing .NET 10 runtime', cancellable: false }, ...)` — non-interactive toast spinner
- [x] Update `SharpLspStatusBar` to show "Installing .NET 10…" via `statusBar.setState(ServerState.Starting)` plus a custom message during acquisition
- [x] Define a typed `DotnetAcquireError` thrown on acquisition failure
- [x] In [src/editors/vscode/src/extension.ts](../../src/editors/vscode/src/extension.ts), insert `step 10c: acquireDotnet10` between line 133 (`initProjectDepsStore`) and line 135 (`activateDeploymentToolkit`); store `dotnetPath` for downstream use
- [x] On `DotnetAcquireError`, render a non-modal error notification with `[Open dot.net]` (uses `vscode.env.openExternal`) and `[Show log]` buttons — both informational, no required action; enter degraded state without throwing
- [x] Register a `sharplsp.retryDotnetAcquisition` command for the degraded-state recovery path (re-runs `acquireDotnet10` and resumes activation if it succeeds)
- [x] In [src/editors/vscode/src/client.ts](../../src/editors/vscode/src/client.ts), extend `sidecarEnv` (lines 78–87) to accept `dotnetPath` and set `DOTNET_ROOT` to its directory on the env passed to the Rust LSP host
- [x] Update `client.start(...)` signature in extension.ts to thread `dotnetPath` through

### Rust host (sidecar spawn)

- [x] Locate the Rust sidecar spawn site — `src/sharplsp/src/sidecar/manager.rs` lines 168–179 (`tokio::process::Command::new(&self.spawn_command)`)
- [x] Verify `Command::spawn` inherits the parent process env — confirmed: no `env_clear` / `env_remove` / explicit `.env(…)` calls anywhere in `src/sharplsp/src/sidecar/`, so `DOTNET_ROOT` flows VS Code → sharplsp → sidecar via tokio's default env inheritance
- [~] Unit test for `DOTNET_ROOT` propagation — skipped per AGENTS.md ("No unit tests. Only COARSE e2e tests."). The end-to-end activation checklist below validates the full path.

### Specs & docs

- [x] Rewrite [DIST-RUNTIME-ACQUIRE](../specs/DISTRIBUTION-SPEC.md) from a runtime prerequisite into .NET 10 SDK acquisition via the .NET Install Tool
- [x] Add the C# Dev Kit `extensionDependencies` pattern to [DIST-RUNTIME-ACQUIRE](../specs/DISTRIBUTION-SPEC.md)
- [x] Update [DIST-EDITOR-CONTRACT](../specs/DISTRIBUTION-SPEC.md) for degraded mode and SDK acquisition
- [x] Update [DIST-FORBIDDEN](../specs/DISTRIBUTION-SPEC.md): prohibit required-action UI and hand-rolled .NET acquisition
- [x] Update DISTRIBUTION-PLAN.md (this file) with the new TODO block and Context section
- [x] Add a callout from [SHARPLSP-DISTRIBUTION](../specs/SHARPLSP-SPEC.md) to [DIST-RUNTIME-ACQUIRE](../specs/DISTRIBUTION-SPEC.md)

### Verification (clean Windows machine, no .NET 10 installed)

- [ ] `make _package-vsix-win32-x64 VERSION=0.1.1` succeeds
- [ ] Uninstall SharpLsp: `code --uninstall-extension nimblesite.sharplsp`
- [ ] Uninstall the .NET Install Tool: `code --uninstall-extension ms-dotnettools.vscode-dotnet-runtime`
- [ ] `code --install-extension target/dist/sharplsp-win32-x64.vsix` — VS Code auto-installs the .NET Install Tool dependency without prompting
- [ ] `code --list-extensions | grep ms-dotnettools.vscode-dotnet-runtime` prints the ID
- [ ] Open a `.csproj`-containing folder. Observe the `SharpLsp: Installing .NET 10 runtime` toast appear with spinner, plus the status-bar message. No buttons. 30-90 s later toast disappears.
- [ ] LSP completion works on a `.cs` file
- [ ] Reload window — toast does NOT reappear (cached); activation is instant
- [ ] SharpLsp output channel logs `step 10c: acquireDotnet10` and `acquired dotnet at <path>`
- [ ] Delete cache (`rmdir /s /q "%APPDATA%\Code\User\globalStorage\ms-dotnettools.vscode-dotnet-runtime"`), reload — toast reappears, re-downloads, re-activates
- [ ] Disconnect network, delete cache, reload — non-modal error notification appears with `[Open dot.net]` link; `[Show log]` opens the log file; `sharplsp.retryDotnetAcquisition` command shows in palette
- [ ] Reconnect network, run `sharplsp.retryDotnetAcquisition` — acquisition completes, LSP starts
- [ ] Repeat all of the above on macOS (darwin-arm64) and Linux (linux-x64)
- [ ] Confirm Shipwright no longer reports `Deployment toolkit (sharplsp-sidecar-csharp): version check failed... no resolved source`

### Failure UX — silent activation failure must be impossible

Triggered by the v0.1.0 production log captured 2026-04-30: missing bundled binaries caused `activate()` to throw, which VS Code logs to its developer console where users do not see it. Spec section: `[DIST-FAILURE-UX]`.

- [x] Introduce `src/editors/vscode/src/result.ts` with `Result<T, E>`, `ok()`, `err()` per AGENTS.md "all fallible functions return Result<T, E>"
- [x] Rewrite `src/editors/vscode/src/dotnetRuntime.ts` so `acquireDotnet10` returns `Result<string>` (no throws); `safeExecuteCommand` adapts upstream rejections into `Err`
- [x] Add the missing `architecture` field to both `dotnet.acquire` and `dotnet.findPath` payloads (per `[DIST-API-PARAMETERS]`); export `dotnetArchitecture()` for tests
- [x] In `src/editors/vscode/src/extension.ts`, make `activate()` always resolve — outer catch surfaces a non-modal toast and returns a degraded API
- [x] Replace the `throw new Error(msg)` on the deployment-toolkit failure path with a non-modal toast + degraded return
- [x] Replace the deferred `window.showErrorMessage` on the `client.start` failure with `notifyActivationFailure(headline, detail)` (consistent UX)
- [x] Add `notifyActivationFailure(headline, detail)` exported helper with `[Show Log]` and `[Restart Window]` buttons
- [x] Add `degradedApi()` helper so every error path returns a usable API surface
- [x] Convert the retry command to consume `Result` from `acquireDotnet10`
- [x] Tag every Result-based path with `Implements [DIST-FAILURE-UX]` / `Implements [DIST-API-PARAMETERS]` per AGENTS.md spec-ID rule
- [x] Add `src/editors/vscode/src/test/suite/unit-result.test.ts` — pins the Result type contract *(deleted in the #125 e2e conversion; coverage lives in the e2e suites)*
- [x] Add `src/editors/vscode/src/test/suite/unit-dotnet-runtime.test.ts` — patches `vscode.commands.executeCommand`, asserts the four required fields are sent, asserts no path throws *(deleted in the #125 e2e conversion; `lifecycle-e2e.test.ts` covers the acquisition flow end-to-end)*
- [x] Add `src/editors/vscode/src/test/suite/unit-failure-ux.test.ts` — asserts `activate()` resolves (never rejects), the retry command is registered, `extensionDependencies` declares the .NET Install Tool, `notifyActivationFailure` is exported *(deleted in the #125 e2e conversion; most coverage moved to `lifecycle-e2e.test.ts`/`extension.test.ts` — the `extensionDependencies` guards were dropped and restored below)*

### Salvaged from the `fixrelease` branch (2026-07-16 audit)

A full audit of the retired `fixrelease` branch (39 commits, 90 files) found everything absorbed by main except two items, restored here:

- [x] Restore the `[DIST-RUNTIME-ACQUIRE]` manifest guards dropped by the #125 e2e conversion — `extension.test.ts` now asserts `extensionDependencies` declares the .NET Install Tool and that it resolves in the test host (the test host installs it unconditionally via `.vscode-test.mjs`, so nothing else fails when the declaration is removed)
- [x] Salvage `src/build/vsix/resolve-symlink-stubs.mjs` (from the branch's auto-stash) — resolves Git text-symlink stubs for the icon assets on `core.symlinks=false` checkouts; wired into `pretest`/`vscode:prepublish` per [DIST-VSIX-ASSET-INTEGRITY], invariant asserted e2e in `bundled-binary.test.ts`

### Spec hygiene — sweep numbered headings (AGENTS.md violation)

AGENTS.md mandates hierarchical IDs (`[GROUP-TOPIC]`), uppercase, hyphen-separated, never numbered. Every spec below is converted: none has a heading numbered `N.` or `N.N` (checked 2026-11-10).

- [x] `docs/specs/DISTRIBUTION-SPEC.md` — converted in this rev
- [x] `docs/specs/SHARPLSP-SPEC.md` — 44 numbered headings (cross-link to `DIST-RUNTIME-ACQUIRE` already updated) — no numbered heading remains
- [x] `docs/specs/BINARY-DEPLOYMENT.md` — 6 — no numbered heading remains
- [x] `docs/specs/DEBUGGING-SPEC.md` — 51 — no numbered heading remains
- [x] `docs/specs/DEFINITION-SPEC.md` — 29 — no numbered heading remains
- [x] `docs/specs/DIAGNOSTICS-SPEC.md` — 34 — no numbered heading remains
- [x] `docs/specs/HOVER-SPEC.md` — 18 — no numbered heading remains
- [x] `docs/specs/NUGET-BROWSER-SPEC.md` — 27 — no numbered heading remains
- [x] `docs/specs/PROFILER-SPEC.md` — 34 — no numbered heading remains
- [x] `docs/specs/REFERENCES-SPEC.md` — 22 — no numbered heading remains
- [x] `docs/specs/RIDER-PLUGIN-SPEC.md` — 21 — no numbered heading remains
- [x] `docs/specs/VSCODE-REACTIVITY-SPEC.md` — 10 — no numbered heading remains

### Release

- [ ] Stamp v0.1.1 and re-release once verification passes on all three platforms

## TODO Checklist — clean VSIX payload ([DIST-VSIX-REBUILD])

- [x] Reproduce missing full rebuilds with failing tests for six VSIX entry points and both prebuilt flags.
- [x] Clean Rust objects and every sidecar bin/obj/publish directory before rebuilding; force clean native/managed netcoredbg compilation.
- [x] Run the Roslyn/SDK compatibility regression before staging; make errors fatal.
- [x] Wire package, full-suite, shard, direct-runner and npm lifecycle paths to the rebuild.
- [x] Install the Rust toolchain in CI shards and remove the prebuilt bypass flags.
- [x] Cover all six release target names; fix the internal underscore leaking into platform IDs.
- [x] Complete an uncontended real package build and MTP VSIX feature runs: 22 main-chunk and 11 parity tests passing, each with both old prebuilt flags set; full tooling 39/39 and VS Code lint/type checking pass. Logs: `/tmp/sharplsp-vsix-rebuild.NsFxE8/`. Packaged VSIX SHA-256: `1f36e6117f6a0ed8a0958db833e0cfdfbcc18b3d1bd79510f058fd3afd629b2c`. The initial concurrent-build failure is superseded, not counted as a pass. Tracking: [#279](https://github.com/Nimblesite/SharpLsp/issues/279).
- [x] Retry sidecar `bin`/`obj` removal while restarted language servers design-time-build into it: `reinstall-vsix` failed with `ENOTEMPTY` before rebuilding anything. Regression test races a real writer process (`src/build/vsix/rebuild-contract.test.mjs`).
- [ ] Land the changes and pass combined supported-platform CI; local macOS evidence does not certify Windows/Linux.

## TODO Checklist — dependency vulnerability audit ([DIST-CI-AUDIT])

- [x] `make audit` runs cargo audit, dotnet list package --vulnerable and npm audit over every lockfile/solution
- [x] `src/build/audit/dotnet-vulnerable.mjs` fails the .NET leg (dotnet list exits 0 on findings) + tests in `make _test-tooling`
- [x] `ci-audit.yml` runs `make audit` on every PR (`ci.yml`), weekly on `main`, and as a release gate (`release` needs `audit`)
- [x] Include `audit` in the final CI job's dependencies; YAML-based regression tests guard both CI and Marketplace/Open VSX release enforcement.
- [x] Upgrade `@vscode/test-cli` once a release drops mocha 11 (its nested `diff` 7.0.0 carries low-severity GHSA-73rr-hh4g-fpgx) — the tree now resolves `mocha` 12 with `diff` 9.0.0 (`npm ls diff`), and `npm audit` reports 0 vulnerabilities at every severity

## TODO Checklist — original v0.1.0 work (status snapshot)

### Sidecar dotnet tool packaging

- [x] Add `PackAsTool`, `ToolCommandName`, `PackageId` to C# sidecar `.csproj`
- [x] Add `Authors`, `Description`, `PackageLicenseExpression`, `RepositoryUrl` to C# sidecar
- [x] Add `RollForward` and `CopyLocalLockFileAssemblies` to C# sidecar
- [x] Verify F# sidecar `.fsproj` has all required tool properties
- [x] Add `--version` flag handling to C# sidecar `Program.cs`
- [x] Add `--version` flag handling to F# sidecar `Program.fs`
- [x] Remove `SelfContained` from any sidecar project (confirmed not present in any sidecar .csproj/.fsproj)
- [x] Local dry-run: `dotnet pack` + `dotnet tool install -g` + `--version` check — `make install-binaries` executes this; CI lint job runs `dotnet pack` smoke test

### Rust binary

- [x] `sharplsp --version` prints `sharplsp <semver>`
- [x] E2E test validates version output format

### Release workflow (`.github/workflows/release.yml`)

- [x] Job: `build-vsix` — matrix build; emits the per-platform VSIX AND the
      standalone server archive ([DIST-ARCHIVE]) from one build
- [x] Job: `build-rider` — `buildPlugin` on JDK 21, version-stamped zip
      ([DIST-RIDER-RELEASE])
- [x] Job: `release` — GitHub release with VSIXs + server archives + Rider zip,
      `SHA256SUMS` over all of them, asset-count guard
- [x] Verify the archive on every PR, not just on a tag (`ci-build.yml` runs
      `src/build/packaging/verify-archive.sh linux-x64`)
- [ ] Job: `pack-sidecars` — framework-dependent `dotnet pack`, 2 nupkgs. NOT
      BUILT. The `dotnet pack` smoke test in `ci-build.yml` proves the projects
      pack; nothing publishes them to NuGet.
- [ ] NuGet publish of the two sidecar tool packages. NOT BUILT.
- [x] Job: `publish-homebrew` — renders `Formula/sharplsp.rb` from the published
      archives and pushes to `Nimblesite/homebrew-tap` ([DIST-PATH-PUBLISH])
- [x] Job: `publish-scoop` — renders `bucket/sharplsp.json` and pushes to
      `Nimblesite/scoop-bucket`
- [x] Both skipped on prerelease tags; both fail fast on a missing
      `BREW_SCOOP_PAT`
- [x] Renderer verified on every PR (`src/build/packaging/verify-package-manifests.mjs`
      in `ci-build.yml`), not only at tag time
- [ ] Confirm `BREW_SCOOP_PAT` is granted to `Nimblesite/SharpLsp` — the secret
      exists for Deslop; this repo's access has not been verified
- [ ] First real tag: check `brew install nimblesite/tap/sharplsp` and
      `scoop install nimblesite/sharplsp` end to end
- [ ] Test with a `v*-rc*` tag on a fork

### CI smoke test

- [x] Add `dotnet pack` step to `ci.yml` lint job

### CI wall-clock ([DIST-CI-RUST-SHARDS])

- [x] Split `test-rust` into 4 nextest count-partition shards (`make _test-rust-shard`)
- [x] Union-merge shard lcov + single ratchet gate (`coverage-rust` job, `src/build/coverage/merge-lcov.mjs`)
- [x] Move the `--version` contract checks to a dedicated `version-contract` job
- [x] Run test jobs concurrently with `lint` (removed `needs: lint`)
- [x] Confirm shard wall times on a real PR run; rebalance `SHARD_COUNT` if a shard drifts past ~6 min (2 shards hit 27-30 min → 4)

### Windows VS Code feature chunks ([DIST-CI-WIN-VSIX])

- [x] Replace the `MOCHA_GREP` smoke subset with file-glob chunk selection (`MOCHA_FILES` in `src/test/suite/index.ts`); a glob matching nothing is a hard error
- [x] Declare chunk membership once in `src/editors/vscode/test-chunks.json`, read by `src/build/vsix/vsix-test-chunks.mjs` (`files` / `matrix` / `check`)
- [x] Cover the whole feature surface on Windows. Now **18** chunks, not the original eight —
      `lifecycle`, `lsp`, `fsharp`, `debug`, `debug-stepping`, `debug-breakpoints`,
      `debug-exceptions`, `debug-inspection`, `debug-fsharp`, `debug-session`,
      `debug-advanced`, `rundebug`, `rundebug-commands`, `testexplorer`,
      `testexplorer-frameworks`, `profiler`, `explorer`, `packages`. The debugging surface
      split out of the single `debug` chunk as the netcoredbg work landed; Test Explorer
      and CodeLens left `debug` for `testexplorer`. Membership stays declared once, in
      `src/editors/vscode/test-chunks.json`.
- [x] Guard completeness in lint (`_check-vsix-chunks`) so a new suite cannot silently skip Windows CI
- [x] Build once / fan out: one Windows `build` job publishes host + sidecars; chunks stage via `_stage-vsix-binary-only`
- [x] `fail-fast: false` on the chunk matrix so one feature area's failure never hides the others
- [ ] Confirm per-chunk wall times on a real PR run; split `explorer` / `packages` if either drifts past ~30 min

#### VSIX payload verification ([DIST-VSIX-ASSET-INTEGRITY], [DIST-DEBUGGER-BUNDLE])

- [x] Verify what actually SHIPS, not what happens to sit in the working tree: `src/build/vsix/verify-vsix-payload.mjs` reads `vsce ls` and asserts the host, both sidecars and — on platforms with an upstream prebuilt — `bin/<platform>/netcoredbg/netcoredbg` **and** its `ManagedPart.dll`. A launcher without its managed half is not a debugger.
- [x] Resolve `npx` by its real name so the payload check runs on Windows at all (`npx.cmd` is not spawnable under the bare name)
- [x] Stage netcoredbg from `src/build/vsix/fetch-netcoredbg.sh`, version-pinned to the fork release `3.2.0-1092-sharplsp.1`, cached by version+asset so CI's Windows chunks download it once; `win32-arm64` and `darwin-x64` have no prebuilt and skip cleanly to the PATH / `sharplsp.debug.netcoredbgPath` fallback
- [x] Assert staging from inside the extension host too: `00-vsix-dev-binary-staging.test.ts` runs as the shared head of **every** Windows chunk, so a staging regression fails as itself instead of as a wall of LSP timeouts

#### Windows-only defects the widened gate surfaced immediately

Every one of these shipped green on Ubuntu and had never executed on Windows at all, because the previous `MOCHA_GREP` smoke subset did not select them:

- [x] `bundled-sidecars.test.ts` asserted extensionless `bin/all/sharplsp-sidecar-*`, but Windows stages `…​.exe` (shipwright's bundlePath is `bin/all/…${exe}`). Now uses `exeName()`, matching the contract `00-vsix-dev-binary-staging.test.ts` already documented.
- [x] `bundled-binary.test.ts` compared `extensionPath`-derived paths against shipwright's `Uri.fsPath`-derived path with `strictEqual`. VS Code lowercases the drive letter in `fsPath`, so the same file has two spellings on win32; comparison is now case-insensitive on Windows only (POSIX stays case-sensitive). Shared as `comparablePath()` in `test-helpers.ts`.
- [x] `debug-e2e.test.ts` compared three resolved `program` paths the same way — the auto-detected `.dll` from a real `.csproj`, the `provideDebugConfigurations` default, and the `sharplsp.debugProgram` entry point. All three now use `comparablePath()`.
- [x] `scaffolding-e2e.test.ts` compared `generateFileContent`'s `\n` output against the editor buffer and the saved file. VS Code gives a new document the platform EOL and rewrites inserted text to match, so on Windows both legitimately hold `\r\n`. Now normalized via `comparableText()`; the content assertions are unchanged.
- [x] `testing-lens-e2e.test.ts` asserted the "no discovered test matches" warning path using a fixture method named `Adds_TwoNumbers` — the same name `test-explorer-e2e.test.ts` discovers into the shared `SharpLspTestController`. The suite therefore passed or failed on whether that discovery won the race (green on Ubuntu, red on Windows). Fixture methods are now suite-unique (`Lens_Adds*`), so the precondition holds regardless of execution order.
  - **Open product bug this de-pressurized:** `runTestByMethodName` ([src/test-lens.ts](../../src/editors/vscode/src/test-lens.ts)) discards the URI its command receives and matches ANY discovered test whose id's last dot-segment equals the bare method name, last-match-wins — so run/debug-at-cursor can execute a test from a different project, and `findResultByMethodName` mis-attributes the CodeLens badge the same way. The rename is still correct (suites must be order-independent), but the collision is now untested. Needs a URI/project-scoped lookup plus a regression test.

Two further failure classes were investigated and turned out **not** to be defects, so no code changed:

- C# completion (`completions-visible`, `lsp-integration`) reporting kind `Text(0)` instead of `Property(9)`, and all four F# completion suites exhausting their poll, were both traced to a **stale sidecar build in the working tree**, not to the suites and not to the product. Once the sidecars were rebuilt, `lsp` ran 63/0 and `fsharp` 35/0. Do not "fix" these by loosening the poll predicates: waiting for a Roslyn-backed `CompletionItemKind` converts a clear `0 !== 9` assertion failure into an opaque 90-second mocha timeout, which is strictly worse to diagnose. Rebuild the sidecars first (`make _build-dotnet`) before believing a completion failure.

### CI workflow layout ([DIST-CI-LAYOUT])

- [x] Resolve profiler citations from the pinned lspkit spec, with a CLI regression.
- [x] Skip profiler code generation and compilation when the VS Code dependency cache hits.
- [x] Track product videos with repository-local Git LFS and fetch LFS content in Pages deployment.
- [x] Repair Windows skill-directory stubs as junctions during setup; preserve working macOS links and live canonical skill updates.
- [ ] Verify the build-once/artifact-only handoff in PR CI ([DIST-CI-ARTIFACT-TESTS]):
      precompiled Release .NET tests, Rust/Zed nextest archives, Rider plugin/test
      outputs, packaged VSIX runtime plus private source map and static fixtures.
      Regression guards cover npm's nested rebuild, no-build test recipes,
      one shard owner per platform, post-remap vendor exclusion and phase gating.
      Do not mark complete until the changed pipeline itself passes.
      Local validation (macOS, 2026-09-23): 1,037 precompiled .NET tests; both
      Release nextest partitions (353 + 329, Rust coverage 95.065%); 31 Zed and
      8 Rider tests with their existing coverage gates; packaged-VSIX debug-tests
      (69) and C#/F# MTP parity (8). No vendor sources remain in VSIX reports.
      Actionlint, TypeScript/ESLint, 77 tooling checks and 17 CI guards pass;
      npm audit reports zero vulnerabilities. Linux/Windows PR handoff remains
      to be verified; local results are not a claim that the new CI matrix passed.

- [x] Fail closed on changed-file API failures, partial pagination and empty responses; execute the real YAML classifier in regression tests ([DIST-CI-CLASSIFICATION], #288). Three red cases before the fix; 12 classifier/security guards pass after it, including the PR-only trigger contract.
- [ ] Verify the classifier fix in a full green PR run before merging; require terminal `CI` through the live main ruleset, with no bypass actors.
- [x] Split `ci.yml` into reusable workflows, one per phase: `ci-analyse`,
      `ci-build`, `ci-test-rust`, `ci-test-dotnet`, `ci-test-vsix`,
      `ci-test-vsix-windows`, `ci-test-editors`, `ci-coverage`
      ([DIST-CI-LAYOUT])
- [x] Order those workflows into five strict phases: ANALYSE -> FULL BUILD
      (both platforms in parallel) -> CACHE -> TEST (every suite exactly
      once) -> COVERAGE CHECK. The Windows build used to sit in the test
      phase gated on the Ubuntu build it consumes nothing from, which put
      18 minutes of serialised building in front of the slowest tests
- [x] De-duplicate the PATH-purge step into `src/build/vsix/purge-path-binaries.sh` (was inline in three jobs)
- [x] De-duplicate the test-host env scrubbing into the `VSIX_TEST_ENV` Make variable
- [x] Fix the Rust test job's NuGet cache step (was `actions/setup-node` with `actions/cache` inputs, so it never cached)

### VS Code extension (`install.ts`)

- [x] Replace HTTPS download path with package-manager-driven install
- [x] Version check via `--version` spawn for all three binaries
- [x] Package manager presence checks (brew/scoop/dotnet)
- [x] Modal prompts for install/update
- [x] Remove `downloadToFile`, `extractTarGz`, `downloadAndInstall`
- [x] Remove bundled binary path, `~/.local` staging path

### Makefile

- [x] Add `install-rust` target (copies sharplsp to `$PREFIX/bin`)
- [x] Add `install-sidecars` target (dotnet tool install from local nupkgs)
- [x] Keep `install-binaries` as alias for both
- [x] Verify `test-vsix` still works with new install layout — `make test-vsix` stages binaries at `$(PREFIX)` and runs tests with coverage; all passing
- [x] `reinstall-vsix` runs the whole local loop in order: uninstall → kill → `clean` → rebuild host + both sidecars + extension → verify payload → package → install ([DIST-VSIX-DEV-INSTALL])
- [x] `_build-vsix` gates on `_verify-vsix-payload` before packaging, so a half-finished stage can never reach `--install-extension` ([DIST-VSIX-CONTENTS])
- [x] the dev VSIX is packaged `--target $(HOST_PLATFORM)`, the same shape every released VSIX has ([DIST-VSIX-DEV-INSTALL])
- [x] `src/build/make/reinstall-loop.test.mjs` asserts that ordering and the CLI/`--force`/manifest-id contracts against the real Makefile, wired into `make _test-tooling`

### Documentation

- [x] Create `docs/specs/DISTRIBUTION-SPEC.md`
- [x] Create `docs/plans/DISTRIBUTION-PLAN.md`
- [x] Add Distribution section to `docs/specs/SHARPLSP-SPEC.md`

### SDK pin (global.json) ([DIST-RUNTIME-ACQUIRE])

Fixes the defect where every `dotnet` entry point failed with exit code 155 on a
machine whose installed .NET 10 SDK sat in a different feature band from the one
`global.json` pins. Acquisition treated "any SDK >= 10.0" as compatible, so it
reported success on an SDK the workspace could never use.

- [x] `global-json.ts`: pin discovery, `rollForward` evaluation, installed-SDK enumeration
- [x] Reject a found SDK that cannot satisfy the workspace pin, so acquisition proceeds
- [x] Request the **pinned** version from `dotnet.acquireGlobalSDK`, not the `10.0` band
- [x] Automatically acquire the exact pin through the .NET Install Tool when no installed host satisfies both workspace and sidecar requirements; a mismatched host plus a manual Install button is not success (#297).
- [x] Surface the pin, its `global.json`, and the installed SDKs instead of a bare exit code 155
- [x] Wire `configureDotnet()` at activation so builds/tests run the resolved SDK, not `$PATH`'s
- [x] Bound Install Tool calls so a stalled elevation prompt cannot wedge the extension host
- [x] Regression suite `sdk-pin.test.ts`, registered in the `workspace` chunk
- [x] `src/build/ci/check-sdk-pin.mjs` fails CI when `global.json` and the workflow `dotnet-version` pins diverge
- [x] #297: validate the sidecar SDK/runtime independently of the workspace pin for existing, alternate-root and acquired hosts; never accept a .NET 9-only host for net10.0 sidecars.
- [x] #297: on fresh installation of an older pin, also acquire the .NET 10 SDK when required and verify both capabilities coexist without relaxing `global.json`.
- [x] #297: real-host tests reproduced exit 150 and the missing automatic SDK install request before the fixes. Cover separate roots, fresh acquisition, existing compatible installs and SDK files without the runtime, launching both staged F# and C# release sidecars. Register in the Linux/Windows `workspace` CI chunk.
- [x] #297: replace blanket prerelease rejection with the runtime floor comparison after two real-sidecar regression cases failed; keep the below-floor rejection assertions unchanged.
- [x] #297: propagate the selected host into Shipwright probes as well as the Rust host. The unchanged deployment test reproduced failures with inherited `DOTNET_ROOT` and `DOTNET_ROOT_ARM64` pointing at a .NET 9-only root before the respective production fixes.
- [ ] #297: verify the new regression suite in green Linux and Windows PR checks before release.

### External prerequisites (manual, pre-merge)

- [ ] Create GitHub repo `Nimblesite/homebrew-tap` (empty, default branch `main`)
- [ ] Create GitHub repo `Nimblesite/scoop-bucket` (empty, default branch `main`)
- [ ] Create PAT with `contents:write` on both repos → add as `BREW_SCOOP_PAT`
- [ ] Create NuGet.org API key → add as `NUGET_API_KEY`
- [ ] Reserve `SharpLsp.Sidecar.CSharp` and `SharpLsp.Sidecar.FSharp` on nuget.org

### Verification

- [ ] Local dry-run of sidecar packaging (pack → install → `--version`)
- [ ] VSIX verification: version mismatch triggers modal with correct command
- [ ] Tag-driven end-to-end on test fork
- [ ] Clean macOS VM: brew install + dotnet tool install → extension activates
- [ ] Clean Windows VM: scoop install + dotnet tool install → extension activates
