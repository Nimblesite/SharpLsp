//! What a rescan reloads: native watcher loss says events may be missing, so a
//! compiler reloads exactly when something it opened or loaded changed after its
//! last open. [DIAG-LSP-REFRESH] [SIDECAR-PROCESS-MEMORY] (#566)
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;

use super::contract::{apply_over, graph, pull_session_over, rescan, select_and_open};
use crate::host_state::Host;
use crate::sidecar::fake_compiler::{Fake, answering};
use crate::tree_sitter_parse::LangId;

/// A fixture workspace of `files` under a fresh directory.
pub(super) fn workspace(files: &[(&str, &str)]) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    for (relative, text) in files {
        let path = dir.path().join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
    }
    Ok(dir)
}

/// A real edit lands well after the open it follows; Linux stamps files from
/// a coarse clock, so writing within its tick would predate the open.
pub(super) fn write_later(path: &std::path::Path, text: &str) -> Result<()> {
    std::thread::sleep(Duration::from_millis(50));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(std::fs::write(path, text)?)
}

/// Connect an F# fake compiler with `entries` and initialize a pull session on it.
fn fsharp_session(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    entries: &[(&str, &str)],
) -> Result<Fake> {
    let fsharp = Fake::connect_as(host, runtime, LangId::FSharp, answering(graph(entries)));
    pull_session_over(host, runtime, [None, Some(&fsharp.manager)])?;
    Ok(fsharp)
}

/// Apply one rescan to `fsharp` and return how many `workspace/open` calls landed since `mark`.
fn rescan_reopens(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    fsharp: &Fake,
    mark: usize,
) -> Result<usize> {
    apply_over(host, runtime, [None, Some(&fsharp.manager)], &rescan())?;
    Ok(fsharp.opened(mark)?.len())
}

/// Native watcher loss (a rescan) says events may be missing, not that inputs
/// changed: a compiler reloads only when a source or project it loaded, the
/// directory holding one, or inherited configuration above it changed after its
/// last open. Build churn elsewhere (`target/`) never reloads and re-restores
/// the workspace. [DIAG-LSP-REFRESH] [SIDECAR-PROCESS-MEMORY] (#566)
#[test]
fn a_rescan_reloads_only_a_compiler_whose_inputs_changed_since_its_open() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = tempfile::tempdir()?;
    let path = |relative: &str| dir.path().join(relative).to_string_lossy().into_owned();
    for directory in ["App/obj", "target"] {
        std::fs::create_dir_all(dir.path().join(directory))?;
    }
    for (relative, text) in [
        ("App/App.fsproj", "<Project/>"),
        ("App/Program.fs", "module Program"),
        ("App/obj/project.assets.json", "{}"),
    ] {
        std::fs::write(path(relative), text)?;
    }
    let fsharp = fsharp_session(
        host,
        &runtime,
        &[(&path("App/Program.fs"), &path("App/App.fsproj"))],
    )?;
    select_and_open(host, &runtime, &fsharp, &path("App/App.fsproj"))?;
    let mark = fsharp.mark()?;
    let reopens_after_rescan = || rescan_reopens(host, &runtime, &fsharp, mark);
    // A real edit lands well after the open it follows; Linux stamps files from
    // a coarse clock, so writing within its tick would predate the open.
    let write_later = |relative: &str, text: &str| -> Result<()> {
        std::thread::sleep(std::time::Duration::from_millis(50));
        Ok(std::fs::write(path(relative), text)?)
    };

    write_later("target/build-output.bin", "churn")?;
    assert_eq!(
        reopens_after_rescan()?,
        0,
        "build churn outside its inputs reloads nothing"
    );
    assert_eq!(
        reopens_after_rescan()?,
        0,
        "nor does a rescan with nothing changed"
    );

    write_later("App/Program.fs", "module Program\nlet edited = 1")?;
    assert_eq!(
        reopens_after_rescan()?,
        1,
        "a source edited after the open reloads"
    );
    assert_eq!(
        reopens_after_rescan()?,
        1,
        "that reload's open consumed the edit"
    );

    write_later("App/Added.fs", "module Added")?;
    assert_eq!(
        reopens_after_rescan()?,
        2,
        "a file added beside its sources reloads"
    );

    write_later("Directory.Build.props", "<Project/>")?;
    assert_eq!(
        reopens_after_rescan()?,
        3,
        "new inherited configuration reloads"
    );
    assert_eq!(
        reopens_after_rescan()?,
        3,
        "and each change reloads exactly once"
    );
    Ok(())
}

/// A rescan replaces events that may have carried an edit to the opened
/// solution, or a project new to the opened folder. Neither is a file the
/// compiler loaded, so only the workspace it opened can tell: v0.33.0 reloaded
/// on every rescan, and a check of loaded files alone never reloaded these.
#[test]
fn a_rescan_reloads_when_the_opened_solution_or_folder_changed() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = workspace(&[
        ("All.sln", "sln v1"),
        ("src/App/App.fsproj", "<Project/>"),
        ("src/App/Program.fs", "module Program"),
        ("src/App/obj/project.assets.json", "{}"),
    ])?;
    let path = |relative: &str| dir.path().join(relative).to_string_lossy().into_owned();
    let fsharp = fsharp_session(
        host,
        &runtime,
        &[(&path("src/App/Program.fs"), &path("src/App/App.fsproj"))],
    )?;
    let reopens_after_rescan = |mark| rescan_reopens(host, &runtime, &fsharp, mark);

    select_and_open(host, &runtime, &fsharp, &path("All.sln"))?;
    let solution = fsharp.mark()?;
    assert_eq!(
        reopens_after_rescan(solution)?,
        0,
        "an untouched solution reloads nothing"
    );
    write_later(&dir.path().join("All.sln"), "sln v2 lists another project")?;
    assert_eq!(
        reopens_after_rescan(solution)?,
        1,
        "the opened solution edited after its open reloads"
    );
    assert_eq!(
        reopens_after_rescan(solution)?,
        1,
        "that reload's open consumed the edit"
    );

    select_and_open(host, &runtime, &fsharp, &path(""))?;
    let folder = fsharp.mark()?;
    assert_eq!(
        reopens_after_rescan(folder)?,
        0,
        "an untouched folder reloads nothing"
    );
    write_later(&dir.path().join("src/Lib/Lib.fsproj"), "<Project/>")?;
    assert_eq!(
        reopens_after_rescan(folder)?,
        1,
        "a project in a new directory of the opened folder reloads"
    );
    assert_eq!(reopens_after_rescan(folder)?, 1, "and reloads once");
    Ok(())
}

/// A compiler that loaded nothing (F# in a folder with no F# project, either
/// compiler in a folder with no .NET at all) has no file to compare, and every
/// rescan used to reload it: build churn raises rescans constantly, so the
/// sidecar re-walked the folder without end and held a core for hours (#153).
/// Only the folder it opened can tell it anything: a project new to it reloads.
#[test]
fn a_rescan_never_reloads_a_compiler_that_loaded_nothing_until_its_folder_changes() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = workspace(&[
        ("README.md", "no .NET here"),
        ("target/debug/output.bin", "built"),
    ])?;
    let path = |relative: &str| dir.path().join(relative).to_string_lossy().into_owned();
    let fsharp = Fake::connect_as(host, &runtime, LangId::FSharp, answering(graph(&[])));
    let csharp = Fake::connect_as(host, &runtime, LangId::CSharp, answering(graph(&[])));
    let compilers = [Some(&csharp.manager), Some(&fsharp.manager)];
    pull_session_over(host, &runtime, compilers)?;
    select_and_open(host, &runtime, &fsharp, &path(""))?;
    let (folder, unopened) = (fsharp.mark()?, csharp.mark()?);
    let reopens_after_rescan = || -> Result<(usize, usize)> {
        apply_over(host, &runtime, compilers, &rescan())?;
        Ok((fsharp.opened(folder)?.len(), csharp.opened(unopened)?.len()))
    };

    assert_eq!(
        reopens_after_rescan()?,
        (0, 0),
        "an untouched folder with no project reloads no compiler"
    );
    for round in 0..5 {
        write_later(&dir.path().join("target/debug/output.bin"), "rebuilt")?;
        write_later(&dir.path().join("target/debug/deps/new.bin"), "churn")?;
        assert_eq!(
            reopens_after_rescan()?,
            (0, 0),
            "build churn round {round} reloads no compiler that loaded nothing"
        );
    }

    // Six rescans so far. Each may ask the compiler what it loaded (its
    // documents and its projects) and nothing more: several hosts run side by
    // side, and build churn never stops.
    let asked = |method: &str| -> Result<usize> { Ok(fsharp.since(folder, method)?.len()) };
    assert_eq!(
        (
            asked("workspace/diagnostics/documents")?,
            asked("workspace/diagnostics/projects")?,
            fsharp.mark()? - folder,
            csharp.mark()? - unopened,
        ),
        (6, 6, 12, 0),
        "an idle rescan costs an open compiler its two graph queries, an unopened one nothing"
    );
    assert_eq!(
        (fsharp.replayed(folder)?, csharp.replayed(unopened)?),
        (Vec::new(), Vec::new()),
        "and replays no buffer into either"
    );

    write_later(&dir.path().join("App.fsproj"), "<Project/>")?;
    assert_eq!(
        reopens_after_rescan()?,
        (1, 0),
        "a project new to the opened folder reloads the compiler that opened it"
    );
    assert_eq!(
        reopens_after_rescan()?,
        (1, 0),
        "that reload's open consumed the new project"
    );
    write_later(&dir.path().join("src/Lib/Lib.fsproj"), "<Project/>")?;
    assert_eq!(
        reopens_after_rescan()?,
        (2, 0),
        "a project in a new directory of the folder reloads it once more"
    );
    assert_eq!(
        reopens_after_rescan()?,
        (2, 0),
        "and a compiler that opened no workspace never reloads"
    );
    Ok(())
}

/// An empty-graph or non-empty-graph compiler that opened a folder must reload
/// on rescan when a project of its language is created, edited or removed inside
/// a subdirectory that ALREADY existed at open — even though the root folder's
/// mtime never moved — while ignoring projects of the other language. (#694)
#[test]
fn a_rescan_finds_projects_in_existing_subdirectories_without_false_reloads() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = workspace(&[
        ("README.md", "existing root file"),
        ("src/notes.txt", "src already exists before open"),
        ("other/App/App.fsproj", "<Project/>"),
        ("other/App/Program.fs", "module Program"),
        ("target/debug/output.bin", "built"),
    ])?;
    let path = |relative: &str| dir.path().join(relative).to_string_lossy().into_owned();
    let empty_fsharp = fsharp_session(host, &runtime, &[])?;
    select_and_open(host, &runtime, &empty_fsharp, &path(""))?;
    let mark = empty_fsharp.mark()?;
    let reopens = || rescan_reopens(host, &runtime, &empty_fsharp, mark);

    assert_eq!(reopens()?, 0, "untouched folder reloads nothing");
    write_later(&dir.path().join("src/CSharpOnly/App.csproj"), "<Project/>")?;
    assert_eq!(
        reopens()?,
        0,
        "a C# project in an existing subdir never reloads an F# compiler"
    );
    write_later(&dir.path().join("src/Lib/Lib.fsproj"), "<Project/>")?;
    assert_eq!(
        reopens()?,
        1,
        "an F# project created inside an ALREADY-EXISTING subdir reloads an empty-graph compiler"
    );
    assert_eq!(reopens()?, 1, "that reload consumed the new project");
    write_later(
        &dir.path().join("src/Lib/Lib.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"/>",
    )?;
    assert_eq!(
        reopens()?,
        2,
        "editing that project in place reloads even when no sources were loaded from it"
    );
    std::fs::remove_file(dir.path().join("src/Lib/Lib.fsproj"))?;
    assert_eq!(
        reopens()?,
        3,
        "removing a project in an existing subdir reloads"
    );

    // Non-empty-graph compiler that loaded `other/App` only: `src/` is NOT between
    // root and its loaded files, yet creating `src/Sibling/Sibling.fsproj` must reload.
    let loaded_fsharp = fsharp_session(
        host,
        &runtime,
        &[(&path("other/App/Program.fs"), &path("other/App/App.fsproj"))],
    )?;
    select_and_open(host, &runtime, &loaded_fsharp, &path(""))?;
    let loaded_mark = loaded_fsharp.mark()?;
    assert_eq!(
        rescan_reopens(host, &runtime, &loaded_fsharp, loaded_mark)?,
        0,
        "untouched loaded graph"
    );
    write_later(&dir.path().join("src/Sibling/Sibling.fsproj"), "<Project/>")?;
    assert_eq!(
        rescan_reopens(host, &runtime, &loaded_fsharp, loaded_mark)?,
        1,
        "a project created in an unrelated existing subdir reloads a folder-opened compiler"
    );
    assert_eq!(
        rescan_reopens(host, &runtime, &loaded_fsharp, loaded_mark)?,
        1,
        "and reloads once"
    );
    Ok(())
}

/// Park a real in-flight hover request and return its live cancellation token + release handle.
fn park_in_flight_request(
    runtime: &tokio::runtime::Runtime,
    dispatcher: &lspkit_server::Dispatcher,
    cancellation: &lspkit_server::CancellationHandle,
    file_path: &str,
) -> Result<(
    lspkit_server::CancellationToken,
    Arc<tokio::sync::Notify>,
    tokio::task::JoinHandle<lspkit_server::HandlerResult>,
)> {
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let wait_release = Arc::clone(&release);
    let _queued = cancellation.queue(
        lspkit_server::RequestId::Number(1),
        Some(lspkit_server::RequestInterest {
            method: "textDocument/hover".to_owned(),
            resource: crate::paths::comparison_key(file_path),
            input: None,
        }),
    )?;
    let call = dispatcher.prepare_call(lspkit_server::RequestId::Number(1), move |cancel| {
        let _sent = ready_tx.send(cancel);
        async move {
            wait_release.notified().await;
            lspkit_server::HandlerResult::Ok(serde_json::Value::Null)
        }
    })?;
    let in_flight = runtime.spawn(call);
    Ok((runtime.block_on(ready_rx)?, release, in_flight))
}

/// Query the semantic memo for a hover on `file_path`, incrementing `computes` on misses.
fn ask_hover_memo(
    host: &Host,
    file_path: &str,
    computes: &Arc<std::sync::atomic::AtomicUsize>,
) -> Result<usize> {
    let key = crate::semantic_memo::Key {
        uri: crate::paths::path_to_lsp_uri(file_path)?
            .as_str()
            .to_owned(),
        method: "textDocument/hover",
        line: 0,
        character: 0,
    };
    let count = Arc::clone(computes);
    drop(host.memo.answer(
        &key,
        1,
        Box::new(move || {
            let _ = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok((serde_json::json!({"contents": "val x: int"}), true))
        }),
    )?);
    Ok(computes.load(std::sync::atomic::Ordering::SeqCst))
}

/// Idle rescans keep in-flight requests, semantic memo, and pull store warm;
/// changed inputs reload, supersede, and invalidate. (#694)
#[test]
fn an_idle_rescan_preserves_requests_and_semantic_memo_until_an_input_changes() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = workspace(&[
        ("App/App.fsproj", "<Project/>"),
        ("App/Program.fs", "module Program"),
        ("App/obj/project.assets.json", "{}"),
        ("target/debug/output.bin", "churn"),
    ])?;
    let path = |relative: &str| dir.path().join(relative).to_string_lossy().into_owned();
    let fsharp = fsharp_session(
        host,
        &runtime,
        &[(&path("App/Program.fs"), &path("App/App.fsproj"))],
    )?;
    let dispatcher = lspkit_server::Dispatcher::new();
    let cancellation = dispatcher.cancellation_handle();
    let (inbound_tx, _inbound_rx) = crossbeam_channel::unbounded();
    crate::pull_diagnostics::state::connect_inputs(host, inbound_tx, cancellation.clone())?;
    select_and_open(host, &runtime, &fsharp, &path("App/App.fsproj"))?;
    let program = path("App/Program.fs");
    let (cancel, release, in_flight) =
        park_in_flight_request(&runtime, &dispatcher, &cancellation, &program)?;

    host.memo.release();
    let computes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    assert_eq!(ask_hover_memo(host, &program, &computes)?, 1);
    let before_result_id = crate::pull_diagnostics::state::store(host)?.result_id(0);

    let idle_notice = lsp_server::Notification::new(
        "workspace/didChangeWatchedFiles".to_owned(),
        serde_json::json!({ "changes": [], "sharplspRescan": true }),
    );
    crate::pull_diagnostics::requests::Requests::changed(host, &cancellation, &idle_notice);
    let mark = fsharp.mark()?;
    write_later(&dir.path().join("target/debug/output.bin"), "more churn")?;
    assert_eq!(
        rescan_reopens(host, &runtime, &fsharp, mark)?,
        0,
        "no reload on idle rescan"
    );
    assert!(!cancel.is_cancelled(), "idle rescan must not cancel");
    assert_eq!(
        ask_hover_memo(host, &program, &computes)?,
        1,
        "memo stays warm"
    );
    assert_eq!(
        crate::pull_diagnostics::state::store(host)?.result_id(0),
        before_result_id
    );

    write_later(
        &dir.path().join("App/Program.fs"),
        "module Program\nlet y = 2",
    )?;
    assert_eq!(
        rescan_reopens(host, &runtime, &fsharp, mark)?,
        1,
        "edit triggers reload"
    );
    assert!(cancel.is_cancelled(), "changed input supersedes work");
    assert_eq!(
        ask_hover_memo(host, &program, &computes)?,
        2,
        "memo invalidated"
    );
    assert_ne!(
        crate::pull_diagnostics::state::store(host)?.result_id(0),
        before_result_id
    );
    release.notify_one();
    drop(runtime.block_on(in_flight)?);
    Ok(())
}
