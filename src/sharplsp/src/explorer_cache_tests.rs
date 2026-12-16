//! Explorer cache live-buffer coherence during background workspace loads and
//! under aliased/indirect paths. Implements [PERF-PROGRESSIVE-LOAD] and [SE-LIVE-BUFFER].
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use serde::Serialize;

use super::*;
use crate::paths;
use crate::sidecar::fake_compiler::Fake;
use crate::tree_sitter_parse::LangId;

/// Wire shape matching `SidecarDocumentSymbol` (positional `MessagePack` fields).
#[derive(Serialize)]
struct WireSymbol<'a>(
    &'a str,
    &'a str,
    u32,
    u32,
    u32,
    u32,
    u32,
    u32,
    u32,
    u32,
    Vec<()>,
);

/// Wire shape matching `FileSymbols` (`(file_path, symbols)`).
#[derive(Serialize)]
struct WireFileSymbols<'a>(&'a str, Vec<WireSymbol<'a>>);

/// Build a fake F# compiler whose `textDocument/documentSymbols` returns `["onDisk"]`
/// while `overlay_synced` is false and `["onDisk", "unsaved"]` once true.
fn fake_fsharp_symbols(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    overlay_synced: Arc<AtomicBool>,
) -> Fake {
    let answers: crate::sidecar::fake_compiler::Answers = Arc::new(move |method, log| {
        if method != DOCUMENT_SYMBOLS {
            return rmp_serde::to_vec(&Vec::<()>::new()).unwrap_or_default();
        }
        let payload = log.last().map_or(&[][..], |(_, body)| body.as_slice());
        let (files,): (Vec<String>,) = rmp_serde::from_slice(payload).unwrap_or_default();
        let synced = overlay_synced.load(Ordering::Acquire);
        let reply: Vec<WireFileSymbols<'_>> = files
            .iter()
            .map(|path| {
                let mut syms = vec![WireSymbol(
                    "onDisk",
                    "Function",
                    1,
                    0,
                    1,
                    10,
                    1,
                    4,
                    1,
                    10,
                    vec![],
                )];
                if synced {
                    syms.push(WireSymbol(
                        "unsaved",
                        "Function",
                        2,
                        0,
                        2,
                        11,
                        2,
                        4,
                        2,
                        11,
                        vec![],
                    ));
                }
                WireFileSymbols(path.as_str(), syms)
            })
            .collect();
        rmp_serde::to_vec(&reply).unwrap_or_default()
    });
    Fake::connect_as(host, runtime, LangId::FSharp, answers)
}

/// Reading F# symbols while `loading_workspace()` is true (so the open buffer's
/// `didChange` is deferred and FCS parses old disk text) must NOT poison the cache
/// under the unsaved VFS digest once the workspace finishes loading.
#[test]
fn fsharp_symbols_does_not_poison_cache_with_stale_disk_parse_while_loading() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = tempfile::tempdir()?;
    let sln = dir.path().join("CachePoison.slnx");
    let main_fs = dir.path().join("Main.fs");
    std::fs::write(&sln, "<Solution />")?;
    std::fs::write(&main_fs, "module Main\nlet onDisk = 1\n")?;
    let sln_str = sln.to_string_lossy().into_owned();
    let file_str = main_fs.to_string_lossy().into_owned();

    let vfs = &host.vfs;
    vfs.open(
        paths::path_to_lsp_uri(&file_str)?,
        2,
        "module Main\nlet onDisk = 1\nlet unsaved = 2\n".to_owned(),
    );

    let overlay_synced = Arc::new(AtomicBool::new(false));
    let compiler = fake_fsharp_symbols(host, &runtime, Arc::clone(&overlay_synced));
    select(host, &sln_str);

    // 1. While loading, `didChange` is deferred; FCS only sees on-disk symbols.
    let ticket = compiler.manager.begin_workspace_open(None);
    assert!(compiler.manager.defer_editor_update(&file_str));
    let during_load = runtime.block_on(fsharp_symbols(
        &sln_str,
        std::slice::from_ref(&file_str),
        Coverage::Solution,
        compiler.manager.asking(),
    ))?;
    let during_names: Vec<&str> = during_load
        .get(&file_str)
        .context("during-load symbols")?
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(during_names, ["onDisk"]);

    // 2. Load completes and overlays sync to FCS; VFS buffer itself has not changed.
    drop(ticket);
    compiler.manager.mark_workspace_open_finished();
    overlay_synced.store(true, Ordering::Release);
    let _synced = runtime.block_on(
        compiler
            .manager
            .request("workspace/diagnostics/documents", rmp_serde::to_vec(&())?),
    )?;

    // 3. Re-asking symbols with the SAME unsaved buffer must NOT serve the stale cached parse.
    let after_load = runtime.block_on(fsharp_symbols(
        &sln_str,
        std::slice::from_ref(&file_str),
        Coverage::Solution,
        compiler.manager.asking(),
    ))?;
    let after_names: Vec<&str> = after_load
        .get(&file_str)
        .context("post-load symbols")?
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(
        after_names,
        ["onDisk", "unsaved"],
        "post-load symbols must reflect the unsaved buffer, not a stale parse cached during load"
    );
    Ok(())
}

/// Unsaved VFS buffers opened via their canonical path must still stamp as live
/// `Stamp::Digest` (and invalidate on edits) when queried via an indirect or symlinked path.
#[test]
fn stamp_matches_unsaved_vfs_buffer_under_indirect_and_aliased_paths() -> Result<()> {
    let host = &Host::default();
    let dir = tempfile::tempdir()?;
    let real_dir = dir.path().join("real");
    std::fs::create_dir_all(&real_dir)?;
    let file = real_dir.join("Main.fs");
    std::fs::write(&file, "module Main\nlet saved = 0\n")?;
    let canonical = std::fs::canonicalize(&file)?;
    let uri = paths::path_to_lsp_uri(&canonical.to_string_lossy())?;

    let vfs = &host.vfs;
    vfs.open(uri.clone(), 1, "module Main\nlet v1 = 1\n".to_owned());

    // Indirect `..` spelling works on every OS.
    let indirect = real_dir
        .join("..")
        .join("real")
        .join("Main.fs")
        .to_string_lossy()
        .into_owned();
    let first = stamp(&indirect, Some(vfs)).context("first indirect stamp")?;
    assert!(
        matches!(first, Stamp::Digest(_)),
        "indirect path must match open VFS buffer, got {first:?}"
    );
    vfs.change(&uri, 2, "module Main\nlet v2 = 2\n".to_owned());
    let second = stamp(&indirect, Some(vfs)).context("second indirect stamp")?;
    assert_ne!(first, second, "unsaved VFS edit must change indirect stamp");

    #[cfg(unix)]
    {
        let alias_dir = dir.path().join("alias");
        std::os::unix::fs::symlink(&real_dir, &alias_dir)?;
        let aliased = alias_dir.join("Main.fs").to_string_lossy().into_owned();
        let alias_first = stamp(&aliased, Some(vfs)).context("first aliased stamp")?;
        assert_eq!(
            alias_first, second,
            "symlinked path must produce the same live VFS digest"
        );
        vfs.change(&uri, 3, "module Main\nlet v3 = 3\n".to_owned());
        let alias_second = stamp(&aliased, Some(vfs)).context("second aliased stamp")?;
        assert_ne!(
            alias_first, alias_second,
            "unsaved edit must invalidate symlinked path stamp"
        );
    }
    Ok(())
}
