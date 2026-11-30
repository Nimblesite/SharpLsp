# lspkit Consolidation Plan

SharpLsp holds no lspkit code: no downloaded release assets, no local copies of lspkit infrastructure. Everything comes
from crates.io, npm or NuGet ([PROFILER-SHARED-LIBRARY]). Tracking issue: #648. lspkit side: lspkit#69, lspkit#70.
Owners coordinate on Too Many Cooks (`lspkit-lead` ↔ `sharplsp-release`).

## [LSPKIT-CONSOLIDATE-NOW] Moved onto the published crate

- [x] `config::find_config_file` → `lspkit::config::find_ancestor`
- [x] `FramedTransport::write_envelope` framing → `lspkit::sidecar::write_frame` (reads already use `lspkit::sidecar::inbound`)

## [LSPKIT-CONSOLIDATE-UPSTREAM] Needs an lspkit release first

- [ ] lspkit#69: the .NET profiler engine on NuGet, with THIRD-PARTY-NOTICES. Decide whether `msdia140.dll` and
      `KernelTraceControl.dll` may be redistributed; drop them if not
- [ ] lspkit#70: the consumer kit (`HotLeakAppFs` and the other fixtures, test-support) on npm
- [ ] VFS: `src/sharplsp/src/vfs.rs` duplicates `lspkit::vfs::Vfs`. lspkit needs path lookup (`text_for_path`,
      canonical-path match), live-or-disk read, and iteration before SharpLsp can delete its copy
- [ ] Tree-sitter: `tree_sitter_parse.rs` keeps its own parse store. Move it onto `lspkit::treesitter::ParseCache`
      (feature `treesitter`), or have lspkit add what is missing (incremental reparse from edits)
- [ ] DAP correlator: `src/editors/vscode/src/dap-correlator.ts` twins `lspkit::sidecar::Correlator`. lspkit publishes a
      TypeScript correlator on npm, then SharpLsp deletes its own

## [LSPKIT-CONSOLIDATE-ADOPT] After the release

- [ ] Reference the engine NuGet package; the VSIX takes the engine from the restore output, not `target/profiler-engine`
- [ ] Add the kit as a VS Code devDependency; `profiler-fixtures.ts` reads it from `node_modules`
- [ ] Delete `tools/ci/fetch-lspkit.mjs`, `_fetch-lspkit` and its callers, `LSPKIT_DIR`, `LSPKIT_SUMS_SHA256`,
      `.lspkit/` (`.gitignore`, `.deslop.toml`), the CI download steps, and `tools/download/pinned.mjs` if unused
- [ ] Delete the VFS, tree-sitter and DAP-correlator copies listed above
- [ ] Add the engine's bundled dependencies to `THIRD-PARTY-NOTICES.md` (or ship lspkit's notices file)
- [ ] Update [PROFILER-SHARED-LIBRARY] in `docs/specs/PROFILER-SPEC.md` and the lspkit lines in `Agents.md`
