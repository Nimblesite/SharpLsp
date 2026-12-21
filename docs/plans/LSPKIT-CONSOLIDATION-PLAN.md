# lspkit Consolidation Plan

SharpLsp holds no lspkit code: no downloaded release assets, no local copies of lspkit infrastructure. Everything comes
from crates.io, npm or NuGet ([PROFILER-SHARED-LIBRARY]). Tracking issue: #648. lspkit side: lspkit#69, lspkit#70.
Owners coordinate on Too Many Cooks (`lspkit-lead` ↔ `sharplsp-release`).

## [LSPKIT-CONSOLIDATE-NOW] Moved onto the published crate

- [x] `config::find_config_file` → `lspkit::config::find_ancestor`
- [x] `FramedTransport::write_envelope` framing → `lspkit::sidecar::write_frame` (reads already use `lspkit::sidecar::inbound`)

## [LSPKIT-CONSOLIDATE-UPSTREAM] Needs an lspkit release first

- [ ] VFS: `src/sharplsp/src/vfs.rs` duplicates `lspkit::vfs::Vfs`. lspkit needs path lookup (`text_for_path`,
      canonical-path match), live-or-disk read, and iteration before SharpLsp can delete its copy
- [ ] Tree-sitter: `tree_sitter_parse.rs` keeps its own parse store. Move it onto `lspkit::treesitter::ParseCache`
      (feature `treesitter`), or have lspkit add what is missing (incremental reparse from edits)
- [ ] DAP correlator: `src/editors/vscode/src/dap-correlator.ts` twins `lspkit::sidecar::Correlator`. lspkit publishes a
      TypeScript correlator on npm, then SharpLsp deletes its own
- [ ] Formal verification core & UI: `src/sharplsp/src/verify/` and `src/editors/vscode/src/verify/` ([VERIFY-INVARIANTS-LSPKIT], #717)
      extract into `lspkit` `crates/lsp-verify` and `packages/lsp-verify-ui` ([lspkit#82](https://github.com/Nimblesite/lspkit/issues/82));
      .NET-specific bridges (LeanTesting, LeanCIL, CsVerify, F#/C# Test Explorer & Solution Explorer glue) remain in SharpLsp

## [LSPKIT-CONSOLIDATE-DOTNET] The .NET profiler is SharpLsp's own

lspkit is language-agnostic, so its .NET adapter, engine and fixtures moved here from lspkit `9b564cc` (MIT).

- [x] Adapter → `src/sharplsp/src/profiler/dotnet`, paths through `crate::paths`
- [x] Engine and its tests → `src/sidecars/SharpLsp.Profiler.Engine(.Tests)`; `make _build-dotnet` publishes it
- [x] `HotLeakApp` / `HotLeakAppFs` → `src/sharplsp/tests/fixtures`
- [x] Deleted `src/build/ci/fetch-lspkit.mjs`, `_fetch-lspkit`, `LSPKIT_*` and `.lspkit/`
- [x] Engine notices in `THIRD-PARTY-NOTICES.md`; [PROFILER-SHARED-LIBRARY] and `Agents.md` updated
- [ ] Port the adapter's Rust e2e suites (`dotnet_e2e`, `dotnet_held_e2e`, `dotnet_fsharp_e2e`) into the host

## [LSPKIT-CONSOLIDATE-ADOPT] After lspkit releases

- [ ] Delete the VFS, tree-sitter and DAP-correlator copies listed above
