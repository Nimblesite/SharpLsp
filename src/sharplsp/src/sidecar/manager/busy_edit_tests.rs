//! An edit or a close never waits for a compiler that is busy: the host keeps
//! the buffer, and the next request hands the latest text over before it is
//! answered. [SHARPLSP-ARCHITECTURE-ROUTING] [PERF-PROGRESSIVE-LOAD] (#237)
//!
//! These drive the real entry points (`didChange`, `didClose`) and closed
//! files; `hand_over_model_tests.rs` replays the proved table.
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::host_state::Host;
use crate::paths;
use crate::sidecar::fake_compiler::{Fake, Fault, Faults, answering, empty, holding};
use crate::tree_sitter_parse::LangId;

/// How long the held compiler waits for its release.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long an edit may take to return while the compiler is held.
const PROMPT: Duration = Duration::from_secs(5);
/// The request the compiler holds.
const SLOW: &str = "textDocument/references";

/// The buffer hand-overs and hovers the compiler received after `mark`, in
/// order, with each buffer's text.
fn received(fake: &Fake, mark: usize) -> Result<Vec<(String, Option<String>)>> {
    let watched = [
        "textDocument/didChange",
        "textDocument/didClose",
        "textDocument/hover",
    ];
    Ok(fake
        .after(mark)?
        .into_iter()
        .filter(|(method, _)| watched.contains(&method.as_str()))
        .map(|(method, payload)| {
            let text = rmp_serde::from_slice::<(String, String)>(&payload).ok();
            (method, text.map(|(_, text)| text))
        })
        .collect())
}

/// Run `edit` on its own thread, as the input loop would, and wait for it.
fn prompt(edit: impl FnOnce() + Send + 'static) -> Result<()> {
    let (done, finished) = mpsc::channel();
    drop(std::thread::spawn(move || {
        edit();
        let _sent = done.send(());
    }));
    finished
        .recv_timeout(PROMPT)
        .context("the edit waited for the busy compiler")
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn edits_and_closes_return_at_once_while_the_compiler_is_busy_and_reach_it_before_the_next_answer()
-> Result<()> {
    let host = Host::default();
    let runtime = Arc::new(tokio::runtime::Runtime::new()?);
    let dir = tempfile::tempdir()?;
    let (edited, closed) = (dir.path().join("Edited.cs"), dir.path().join("Closed.cs"));
    std::fs::write(&closed, "class OnDisk {}")?;
    let (edited, closed) = (
        edited.to_string_lossy().into_owned(),
        closed.to_string_lossy().into_owned(),
    );
    let (faults, begun, release) = holding(SLOW);
    let fake = Fake::connect_faulting(&host, &runtime, LangId::CSharp, answering(empty()), faults);
    let manager = Arc::clone(&fake.manager);
    let uri = paths::path_to_lsp_uri(&edited)?;
    host.vfs.open(uri.clone(), 1, "class First {}".to_owned());

    // An idle compiler takes the edit at once, as before.
    let mark = fake.mark()?;
    crate::semantic::notify_did_change(&edited, "class First {}", &runtime, Some(&manager));
    assert_eq!(
        received(&fake, mark)?,
        [(
            "textDocument/didChange".to_owned(),
            Some("class First {}".to_owned())
        )],
        "an idle compiler is told at once"
    );

    let slow = Arc::clone(&manager);
    let asking = runtime.spawn(async move { slow.request(SLOW, Vec::new()).await });
    begun
        .recv_timeout(PATIENCE)
        .context("the slow request began")?;
    let mark = fake.mark()?;

    // Two edits and a close arrive while the compiler holds the slow request.
    for (version, text) in [(2, "class Second {}"), (3, "class Third {}")] {
        host.vfs.change(&uri, version, text.to_owned());
        let (runtime, manager, path) = (Arc::clone(&runtime), Arc::clone(&manager), edited.clone());
        prompt(move || crate::semantic::notify_did_change(&path, text, &runtime, Some(&manager)))?;
    }
    let (loop_host, loop_runtime, loop_manager) =
        (host.clone(), Arc::clone(&runtime), Arc::clone(&manager));
    let closed_uri = paths::path_to_lsp_uri(&closed)?;
    prompt(move || {
        let engines = [Some(&loop_manager), None];
        let _closed = crate::pull_diagnostics::changes::closed(
            &loop_host,
            &closed_uri,
            &loop_runtime,
            engines,
        );
    })?;
    assert!(
        manager.has_deferred_editor_update(&edited),
        "the edit is kept"
    );
    assert!(
        manager.has_deferred_editor_update(&closed),
        "the close is kept"
    );
    assert_eq!(
        received(&fake, mark)?,
        [],
        "the busy compiler heard nothing"
    );

    release.send(())?;
    let _answered = runtime.block_on(asking)??;
    let _hover = runtime.block_on(manager.request("textDocument/hover", Vec::new()))?;
    let mut after = received(&fake, mark)?;
    let last = after.pop();
    after.sort();
    assert_eq!(
        after,
        [
            (
                "textDocument/didChange".to_owned(),
                Some("class Third {}".to_owned())
            ),
            (
                "textDocument/didClose".to_owned(),
                Some("class OnDisk {}".to_owned())
            ),
        ],
        "the next request hands over only the latest text, and the closed file's disk text"
    );
    assert_eq!(
        last,
        Some(("textDocument/hover".to_owned(), None)),
        "the request is answered after the hand-over"
    );
    assert!(
        !manager.has_deferred_editor_update(&edited),
        "nothing is kept twice"
    );
    Ok(())
}

/// A compiler that hangs up on the second buffer it is handed.
fn hanging_up_on_the_second_buffer() -> Faults {
    let handed = std::sync::atomic::AtomicUsize::new(0);
    Arc::new(move |method, _| {
        let second = method == "textDocument/didChange"
            && handed.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1;
        second.then_some(Fault::HangUp)
    })
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_hand_over_that_fails_keeps_every_buffer_the_compiler_did_not_take() -> Result<()> {
    let host = Host::default();
    let runtime = Arc::new(tokio::runtime::Runtime::new()?);
    let dir = tempfile::tempdir()?;
    let faults = hanging_up_on_the_second_buffer();
    let fake = Fake::connect_faulting(&host, &runtime, LangId::CSharp, answering(empty()), faults);
    let manager = Arc::clone(&fake.manager);
    let owed: Vec<String> = ["One.cs", "Two.cs", "Three.cs"]
        .iter()
        .map(|name| dir.path().join(name).to_string_lossy().into_owned())
        .collect();
    for path in &owed {
        host.vfs
            .open(paths::path_to_lsp_uri(path)?, 1, format!("// {path}"));
        assert!(manager.defer_editor_update(path), "{path} is owed");
    }

    let mark = fake.mark()?;
    let asked = runtime.block_on(manager.request("textDocument/hover", Vec::new()));
    assert!(asked.is_err(), "the request fails with its hand-over");
    let taken = fake.replayed(mark)?;
    assert_eq!(taken.len(), 2, "the compiler hung up on the second buffer");
    let delivered = taken.first().context("one buffer was delivered")?;
    assert!(
        fake.since(mark, "textDocument/hover")?.is_empty(),
        "the request never reached the compiler"
    );
    for path in &owed {
        assert_eq!(
            manager.has_deferred_editor_update(path),
            path != delivered,
            "only the delivered buffer stops being owed: {path}"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn an_edit_an_idle_compiler_cannot_take_stays_owed() -> Result<()> {
    let host = Host::default();
    let runtime = Arc::new(tokio::runtime::Runtime::new()?);
    let dir = tempfile::tempdir()?;
    let edited = dir.path().join("Edited.cs").to_string_lossy().into_owned();
    let dying: Faults = Arc::new(|_, _| Some(Fault::HangUp));
    let fake = Fake::connect_faulting(&host, &runtime, LangId::CSharp, answering(empty()), dying);
    let manager = Arc::clone(&fake.manager);
    host.vfs.open(
        paths::path_to_lsp_uri(&edited)?,
        1,
        "class Kept {}".to_owned(),
    );

    let mark = fake.mark()?;
    crate::semantic::notify_did_change(&edited, "class Kept {}", &runtime, Some(&manager));
    assert_eq!(
        fake.replayed(mark)?,
        std::slice::from_ref(&edited),
        "the idle compiler was told"
    );
    assert!(
        manager.has_deferred_editor_update(&edited),
        "the edit the compiler died on is still owed"
    );
    let told = runtime.block_on(manager.editor_update("textDocument/didClose", &edited, || {
        anyhow::bail!("unreadable")
    }));
    assert_eq!(
        told.err().map(|error| error.to_string()),
        Some("unreadable".to_owned()),
        "a close whose text cannot be read reports it"
    );
    Ok(())
}

/// The closes the compiler received after `mark`: each path with its text.
fn closes(fake: &Fake, mark: usize) -> Result<Vec<(String, String)>> {
    let closes = fake.since(mark, "textDocument/didClose")?;
    closes
        .iter()
        .map(|payload| Ok(rmp_serde::from_slice(payload)?))
        .collect()
}

/// A closed document whose file is gone still hands the file back: the
/// compiler is told it holds no text, on the direct and the deferred path,
/// for C# and F#. A file that exists but cannot be read stays owed and blanks
/// nothing. (#753) [HOVER-FSHARP-OVERLAY] [SHARPLSP-ARCHITECTURE-ROUTING]
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn closing_a_document_whose_file_is_gone_still_drops_the_compilers_buffer() -> Result<()> {
    for (language, extension) in [(LangId::CSharp, "cs"), (LangId::FSharp, "fs")] {
        let host = Host::default();
        let runtime = Arc::new(tokio::runtime::Runtime::new()?);
        let dir = tempfile::tempdir()?;
        let path = |name: &str| {
            let file = dir.path().join(format!("{name}.{extension}"));
            file.to_string_lossy().into_owned()
        };
        let (gone, unreadable, moved) = (path("Gone"), path("Unreadable"), path("Moved"));
        std::fs::create_dir(&unreadable)?;
        let fake = Fake::connect_as(&host, &runtime, language, answering(empty()));
        let manager = Arc::clone(&fake.manager);
        let engines = match language {
            LangId::FSharp => [None, Some(&manager)],
            _ => [Some(&manager), None],
        };
        let close = |file: &str| {
            let uri = paths::path_to_lsp_uri(file)?;
            crate::pull_diagnostics::changes::closed(&host, &uri, &runtime, engines)
        };

        // Direct: an idle compiler is told at once that the file holds nothing.
        let mark = fake.mark()?;
        close(&gone)?;
        assert_eq!(closes(&fake, mark)?, [(gone.clone(), String::new())]);
        assert!(!manager.has_deferred_editor_update(&gone), "{extension}");

        // A file that exists but cannot be read reports it, tells the compiler
        // nothing, and stays owed.
        let mark = fake.mark()?;
        assert!(close(&unreadable).is_err(), "{extension}: the read failure");
        assert_eq!(closes(&fake, mark)?, [], "{extension}: nothing is blanked");
        assert!(manager.has_deferred_editor_update(&unreadable));

        // Deferred: the next request hands the gone file over as empty, still
        // answers, and keeps owing the unreadable one.
        assert!(manager.defer_editor_update(&moved), "{extension}");
        let mark = fake.mark()?;
        let _hover = runtime.block_on(manager.request("textDocument/hover", Vec::new()))?;
        assert_eq!(closes(&fake, mark)?, [(moved.clone(), String::new())]);
        assert!(!manager.has_deferred_editor_update(&moved), "{extension}");
        assert!(manager.has_deferred_editor_update(&unreadable));
        assert_eq!(fake.since(mark, "textDocument/hover")?.len(), 1);
    }
    Ok(())
}

/// Opening a workspace replays every open buffer it lists. An edit that lands
/// while the buffer's older text is on its way must still reach the compiler,
/// or every later answer is about text the user has replaced.
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn an_edit_that_lands_during_a_workspace_opens_replay_still_reaches_the_compiler() -> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let path = std::env::temp_dir().join("Replayed.cs");
    let path = path.to_string_lossy().into_owned();
    let uri = paths::path_to_lsp_uri(&path)?;
    let (faults, begun, release) = holding("textDocument/didChange");
    let listed = rmp_serde::to_vec(&[(&path, "App", "App.csproj")])?;
    let fake = Fake::connect_faulting(&host, &runtime, LangId::CSharp, answering(listed), faults);
    let manager = Arc::clone(&fake.manager);
    let edit = |version, text: &'static str| {
        host.vfs.change(&uri, version, text.to_owned());
        let told = manager.editor_update("textDocument/didChange", &path, || Ok(text.to_owned()));
        runtime.block_on(told)
    };

    // The buffer is owed when the open starts: its replay settles that.
    host.vfs.open(uri.clone(), 1, "class First {}".to_owned());
    assert!(manager.defer_editor_update(&path));
    let (opening, target) = (Arc::clone(&manager), rmp_serde::to_vec("/work/App.sln")?);
    let opening = runtime.spawn(async move { opening.request("workspace/open", target).await });
    begun.recv_timeout(PATIENCE).context("the replay began")?;

    // The compiler is still taking the first text when the user types two more.
    edit(2, "class Second {}")?;
    edit(3, "class Third {}")?;
    release.send(())?;
    release.send(())?;
    let _opened = runtime.block_on(opening)??;
    let _hovered = runtime.block_on(manager.request("textDocument/hover", Vec::new()))?;
    let change = |text: &str| ("textDocument/didChange".to_owned(), Some(text.to_owned()));
    assert_eq!(
        received(&fake, 0)?,
        [
            change("class First {}"),
            change("class Third {}"),
            ("textDocument/hover".to_owned(), None)
        ],
        "the compiler has the latest text, once, before it answers"
    );
    assert!(
        !manager.has_deferred_editor_update(&path),
        "nothing is owed"
    );
    Ok(())
}
