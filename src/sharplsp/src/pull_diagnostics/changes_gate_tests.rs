//! Concurrent open-gate invariants for watched-file reloads, selection advances,
//! and failed solution switches. Implements [PERF-PROGRESSIVE-LOAD],
//! [DIAG-LSP-REFRESH], and [SIDECAR-IPC-DRIVER].
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::json;

use super::contract::{graph, pull_session_over, select_and_open};
use super::reopen;
use crate::paths;
use crate::pull_diagnostics::state;
use crate::sidecar::fake_compiler::{Fake, answering, empty};
use crate::tree_sitter_parse::LangId;
use crate::vfs::Vfs;
use crate::workspace_open::open_workspace_if_current;

const BOUND: Duration = Duration::from_secs(2);

/// Build a fake compiler holding one open document in VFS and an opened solution.
fn opened_compiler_with_overlay(
    runtime: &tokio::runtime::Runtime,
) -> Result<(tempfile::TempDir, Fake, Arc<Vfs>, String, String)> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("Owned.cs").to_string_lossy().into_owned();
    let project = dir.path().join("App.csproj").to_string_lossy().into_owned();
    let workspace = dir.path().join("A.sln").to_string_lossy().into_owned();
    let compiler = Fake::connect_as(
        runtime,
        LangId::CSharp,
        answering(graph(&[(&source, &project)])),
    );
    pull_session_over(runtime, [Some(&compiler.manager), None])?;
    let vfs = Arc::new(Vfs::new());
    vfs.open(paths::path_to_lsp_uri(&source)?, 1, "class Owned {}".into());
    compiler.manager.set_document_source(&vfs);
    select_and_open(runtime, &compiler, &workspace)?;
    Ok((dir, compiler, vfs, source, workspace))
}

/// Holding a concurrent `begin_workspace_open` ticket while waiting on `lock_workspace()`
/// must never AB-BA deadlock `reopen()` during `graph()` or overlay replay.
/// [PERF-PROGRESSIVE-LOAD] [DIAG-LSP-REFRESH]
#[test]
fn reopen_completes_without_deadlock_when_solution_switch_holds_open_ticket() -> Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let (dir, compiler, vfs, source, _first) = opened_compiler_with_overlay(&runtime)?;
    let second = dir.path().join("B.sln").to_string_lossy().into_owned();
    let generation = state::select_workspace_with_generation(&second)?;
    let ticket = compiler.manager.begin_workspace_open(Some(generation));
    let mark = compiler.mark()?;

    // Hold `ticket` for the entire `reopen()` call — exactly what happens when
    // `sharplsp/loadSolution` holds its ticket while blocked on `lock_workspace()`.
    // This deterministically exercises both `graph()` and overlay replay under the lock.
    let reopen_res = runtime.block_on(async {
        tokio::time::timeout(BOUND, reopen(&compiler.manager, &vfs, true)).await
    });
    reopen_res.expect("reopen must not deadlock on concurrent open ticket")?;

    let switch_res = runtime.block_on(async {
        let res = open_workspace_if_current(&compiler.manager, &second, Some(generation)).await;
        drop(ticket);
        res
    })?;
    assert!(
        switch_res,
        "solution switch completed after reopen released workspace lock"
    );
    assert!(
        compiler.opened(mark)?.contains(&second),
        "switched solution opened"
    );
    assert!(
        compiler.replayed(mark)?.contains(&source),
        "open overlay was replayed cleanly"
    );
    Ok(())
}

/// Advancing the workspace selection generation must wake requests already parked
/// in `wait_for_pending_open` on engines whose pending open was superseded.
/// [PERF-PROGRESSIVE-LOAD] [SIDECAR-IPC-DRIVER]
#[test]
fn advancing_selection_wakes_already_parked_open_gate_waiters() -> Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let csharp = Fake::connect_as(&runtime, LangId::CSharp, Arc::new(|_, _| empty()));
    let fsharp = Fake::connect_as(&runtime, LangId::FSharp, Arc::new(|_, _| empty()));
    pull_session_over(&runtime, [Some(&csharp.manager), Some(&fsharp.manager)])?;

    let gen1 = state::select_workspace_with_generation("/w/Mixed.sln")?;
    let _held_obsolete_ticket = fsharp.manager.begin_workspace_open(Some(gen1));

    let answer = runtime.block_on(async {
        let mgr = Arc::clone(&fsharp.manager);
        let mut parked =
            tokio::spawn(async move { mgr.request("textDocument/hover", vec![]).await });
        // Confirm the request is actually parked behind gen1 while gen1 is current.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut parked)
                .await
                .is_err(),
            "hover must wait while gen1 is still current"
        );
        // Switch selection without touching fsharp's held obsolete ticket.
        let gen2 = state::select_workspace_with_generation("/w/CSharpOnly.sln")?;
        assert_ne!(gen2, gen1, "selection generation advanced");
        tokio::time::timeout(BOUND, parked)
            .await
            .expect("parked waiter must wake immediately when its generation is superseded")?
    });

    assert!(answer.is_ok(), "woken request reached the compiler cleanly");
    Ok(())
}

/// A failed `select_workspace_with_generation` in `sharplsp/loadSolution` must not
/// leak `state::loading() == true` for the rest of the connection. [DIAG-TRUTH-GUARANTEES]
#[test]
fn failed_load_solution_selection_does_not_leak_loading_counter() -> Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let compiler = Fake::connect_as(&runtime, LangId::CSharp, Arc::new(|_, _| empty()));
    state::shutdown()?;
    let (client, server) = lsp_server::Connection::memory();
    let dir = tempfile::tempdir()?;
    let sln = dir.path().join("Broken.slnx");
    std::fs::write(&sln, "<Solution><Project Path=\"A/A.csproj\" /></Solution>")?;
    let req = lsp_server::Request::new(
        lsp_server::RequestId::from(1),
        "sharplsp/loadSolution".to_owned(),
        json!({ "solutionPath": sln }),
    );
    let result = crate::solution_load::handle(
        req,
        &runtime,
        [Some(&compiler.manager), None],
        &server,
        &Arc::new(Vfs::new()),
    );
    drop(client);
    assert!(result.is_err(), "stopped session rejects selection");
    assert!(
        !state::loading(),
        "failed loadSolution must roll back LOADS instead of leaking loading() == true"
    );
    Ok(())
}
