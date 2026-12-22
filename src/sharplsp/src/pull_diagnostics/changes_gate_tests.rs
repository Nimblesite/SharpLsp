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
use crate::host_state::Host;
use crate::paths;
use crate::pull_diagnostics::state;
use crate::sidecar::fake_compiler::{Fake, answering, empty};
use crate::tree_sitter_parse::LangId;
use crate::workspace_open::open_workspace_if_current;

const BOUND: Duration = Duration::from_secs(2);

/// Build a fake compiler holding one open document in VFS and an opened solution.
fn opened_compiler_with_overlay(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
) -> Result<(tempfile::TempDir, Fake, String, String)> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("Owned.cs").to_string_lossy().into_owned();
    let project = dir.path().join("App.csproj").to_string_lossy().into_owned();
    let workspace = dir.path().join("A.sln").to_string_lossy().into_owned();
    let compiler = Fake::connect_as(
        host,
        runtime,
        LangId::CSharp,
        answering(graph(&[(&source, &project)])),
    );
    pull_session_over(host, runtime, [Some(&compiler.manager), None])?;
    host.vfs
        .open(paths::path_to_lsp_uri(&source)?, 1, "class Owned {}".into());
    select_and_open(host, runtime, &compiler, &workspace)?;
    Ok((dir, compiler, source, workspace))
}

/// Holding a concurrent `begin_workspace_open` ticket while waiting on `lock_workspace()`
/// must never AB-BA deadlock `reopen()` during `graph()` or overlay replay.
/// [PERF-PROGRESSIVE-LOAD] [DIAG-LSP-REFRESH]
#[test]
fn reopen_completes_without_deadlock_when_solution_switch_holds_open_ticket() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (dir, compiler, source, _first) = opened_compiler_with_overlay(host, &runtime)?;
    let second = dir.path().join("B.sln").to_string_lossy().into_owned();
    let generation = state::select_workspace_with_generation(host, &second)?;
    let ticket = compiler.manager.begin_workspace_open(Some(generation));
    let mark = compiler.mark()?;

    // Hold `ticket` for the entire `reopen()` call — exactly what happens when
    // `sharplsp/loadSolution` holds its ticket while blocked on `lock_workspace()`.
    // This deterministically exercises both `graph()` and overlay replay under the lock.
    let reopen_res = runtime
        .block_on(async { tokio::time::timeout(BOUND, reopen(&compiler.manager, true)).await });
    reopen_res.expect("reopen must not deadlock on concurrent open ticket")?;

    let switch_res = runtime.block_on(async {
        let res = open_workspace_if_current(&compiler.manager, &second, Some(generation), 0).await;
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
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let csharp = Fake::connect_as(host, &runtime, LangId::CSharp, Arc::new(|_, _| empty()));
    let fsharp = Fake::connect_as(host, &runtime, LangId::FSharp, Arc::new(|_, _| empty()));
    pull_session_over(
        host,
        &runtime,
        [Some(&csharp.manager), Some(&fsharp.manager)],
    )?;

    let gen1 = state::select_workspace_with_generation(host, "/w/Mixed.sln")?;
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
        let gen2 = state::select_workspace_with_generation(host, "/w/CSharpOnly.sln")?;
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
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let compiler = Fake::connect_as(host, &runtime, LangId::CSharp, Arc::new(|_, _| empty()));
    state::shutdown(host);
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
        host,
        req,
        &runtime,
        [Some(&compiler.manager), None],
        &server,
    );
    drop(client);
    assert!(result.is_err(), "stopped session rejects selection");
    assert!(
        !state::loading(host),
        "failed loadSolution must roll back LOADS instead of leaking loading() == true"
    );
    Ok(())
}

/// Wait up to `BOUND` until `condition` holds.
fn wait_until(condition: impl Fn() -> bool, reason: &str) {
    let deadline = std::time::Instant::now() + BOUND;
    while !condition() {
        assert!(std::time::Instant::now() < deadline, "{reason}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Moving `csharp.solution_path` live while F#'s startup open is in flight must not
/// strand F# in `loading_workspace() == true`, and must reopen F# when the new
/// solution holds F# projects. [PERF-PROGRESSIVE-LOAD] [CONFIG-RESOLUTION-LIVE]
#[test]
fn settings_changed_reopens_fsharp_and_never_strands_inflight_startup_open() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = tempfile::tempdir()?;
    let cs_sln = dir.path().join("CSharpOnly.slnx");
    let mixed_sln = dir.path().join("Mixed.slnx");
    std::fs::write(
        &cs_sln,
        "<Solution><Project Path=\"App/App.csproj\" /></Solution>",
    )?;
    std::fs::write(
        &mixed_sln,
        "<Solution><Project Path=\"App/App.csproj\" /><Project Path=\"Lib/Lib.fsproj\" /></Solution>",
    )?;
    let cs_str = cs_sln.to_string_lossy().into_owned();
    let mixed_str = mixed_sln.to_string_lossy().into_owned();

    let csharp = Fake::connect_as(host, &runtime, LangId::CSharp, Arc::new(|_, _| empty()));
    let fsharp = Fake::connect_as(host, &runtime, LangId::FSharp, Arc::new(|_, _| empty()));
    pull_session_over(
        host,
        &runtime,
        [Some(&csharp.manager), Some(&fsharp.manager)],
    )?;
    let (client, _rx) = crossbeam_channel::unbounded();
    let mut configuration = crate::configuration::Configuration::new(dir.path().to_path_buf());
    let initial_config = configuration.config()?;
    let mut choice = crate::workspace_open::SolutionChoice::new(
        Some(dir.path()),
        None,
        &initial_config,
        &client,
        true,
    );

    // 1. Startup selects the folder and spawns F#'s gen=1 open while paused behind lock_workspace.
    let root = dir.path().to_path_buf();
    state::select_workspace(host, &root.to_string_lossy())?;
    let hold_fsharp = runtime.block_on(fsharp.manager.lock_workspace());
    let follow_up = crate::workspace_open::OpenFollowUp::new(&initial_config, None, None);
    crate::workspace_open::start_sidecar(Some(&fsharp.manager), Some(&root), follow_up, &runtime);
    assert!(fsharp.manager.loading_workspace());

    // 2. Live config moves to CSharpOnly.slnx while F#'s gen=1 open is still in flight.
    configuration.update(&json!({"sharplsp":{"csharp":{"solution_path":"CSharpOnly.slnx"}}}))?;
    choice.settings_changed(
        host,
        &configuration,
        [Some(&csharp.manager), Some(&fsharp.manager)],
        &runtime,
    );
    drop(hold_fsharp);

    wait_until(
        || csharp.opened(0).is_ok_and(|o| o.contains(&cs_str)),
        "C# must open CSharpOnly.slnx",
    );
    wait_until(
        || fsharp.manager.workspace_open_finished() && !fsharp.manager.loading_workspace(),
        "F# must finish loading instead of stranding in loading_workspace() forever",
    );
    assert!(
        fsharp.opened(0)?.contains(&cs_str),
        "in-flight F# open must be replaced with CSharpOnly.slnx"
    );

    // 3. Moving to Mixed.slnx opens it in both C# and F#.
    let fs_mark = fsharp.mark()?;
    configuration.update(&json!({"sharplsp":{"csharp":{"solution_path":"Mixed.slnx"}}}))?;
    choice.settings_changed(
        host,
        &configuration,
        [Some(&csharp.manager), Some(&fsharp.manager)],
        &runtime,
    );
    wait_until(
        || csharp.opened(0).is_ok_and(|o| o.contains(&mixed_str)),
        "C# must open Mixed.slnx",
    );
    wait_until(
        || fsharp.opened(fs_mark).is_ok_and(|o| o.contains(&mixed_str)),
        "F# must open Mixed.slnx when solution_path moves to a mixed solution",
    );
    Ok(())
}

/// Holding an active editor document during a solution switch must never
/// self-deadlock `workspace/activeDocument` or `logging/configure` behind the
/// open's own `WorkspaceOpenTicket`. [PERF-PROGRESSIVE-LOAD] [SIDECAR-OBSERVABILITY]
#[test]
fn open_with_active_document_and_live_logging_never_deadlocks_on_own_ticket() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (dir, compiler, source, _first) = opened_compiler_with_overlay(host, &runtime)?;
    host.set_active_document(Some(source.clone()));
    let second = dir
        .path()
        .join("WithActive.sln")
        .to_string_lossy()
        .into_owned();
    let generation = state::select_workspace_with_generation(host, &second)?;
    let ticket = compiler.manager.begin_workspace_open(Some(generation));
    let mark = compiler.mark()?;
    let opened = runtime.block_on(async {
        tokio::time::timeout(BOUND, async {
            crate::workspace_open::configure_logging(&compiler.manager, "Debug").await;
            open_workspace_if_current(&compiler.manager, &second, Some(generation), 0).await
        })
        .await
    });
    drop(ticket);
    assert!(opened.expect("activeDocument and logging/configure must not deadlock")?);
    assert!(
        compiler.opened(mark)?.contains(&second),
        "switched solution opened"
    );
    assert!(
        compiler.replayed(mark)?.contains(&source),
        "open overlay replayed"
    );
    Ok(())
}
