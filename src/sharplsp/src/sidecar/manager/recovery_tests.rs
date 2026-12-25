//! A respawned compiler restores the workspace it had only while that
//! workspace still exists, and every open buffer it still loads.
//! [DIAG-TRUTH-RECOVERY]
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};

use crate::host_state::Host;
use crate::paths;
use crate::sidecar::fake_compiler::{Fake, Fault, Faults, answering, empty};
use crate::tree_sitter_parse::LangId;

/// The open C# buffers every replay test holds.
const BUFFERS: [&str; 3] = ["First.cs", "Middle.cs", "Last.cs"];

/// A compiler that answers `fault` to the replay of each buffer in `faulted`.
fn faulting(faulted: Vec<String>, fault: fn(&str) -> Fault) -> Faults {
    Arc::new(move |method, payload| {
        let (path, _text) = rmp_serde::from_slice::<(String, String)>(payload).ok()?;
        (method == "textDocument/didChange" && faulted.contains(&path)).then(|| fault(&path))
    })
}

/// The C# compiler refuses a buffer it does not load, as Roslyn does.
fn not_found(path: &str) -> Fault {
    Fault::Refuse(format!("Document not found: {path}"))
}

/// A compiler holding [`BUFFERS`] open, faulting the replay of those at `faulted`;
/// the manager and its buffers' paths.
fn holding_buffers(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    dir: &std::path::Path,
    faulted: &[usize],
    fault: fn(&str) -> Fault,
) -> Result<(Fake, Vec<String>)> {
    let buffers: Vec<String> = BUFFERS
        .iter()
        .map(|name| dir.join(name).to_string_lossy().into_owned())
        .collect();
    let picked = faulted
        .iter()
        .filter_map(|&index| buffers.get(index).cloned());
    let faults = faulting(picked.collect(), fault);
    let fake = Fake::connect_faulting(host, runtime, LangId::CSharp, answering(empty()), faults);
    for buffer in &buffers {
        host.vfs
            .open(paths::path_to_lsp_uri(buffer)?, 1, "class C {}".to_owned());
    }
    Ok((fake, buffers))
}

/// After a respawn the compiler refuses the buffers at `refused`: the restore
/// still finishes, every buffer was offered once, and nothing replays again.
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn restores_past(host: &Host, refused: &[usize]) -> Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = tempfile::tempdir()?;
    let (fake, mut buffers) = holding_buffers(host, &runtime, dir.path(), refused, not_found)?;
    let mark = fake.mark()?;
    let _restored = respawn(&runtime, &fake)
        .with_context(|| format!("a refusal of {refused:?} still restores"))?;
    let mut offered = fake.replayed(mark)?;
    offered.sort();
    buffers.sort();
    assert_eq!(
        offered, buffers,
        "every open buffer is offered exactly once"
    );
    let settled = fake.mark()?;
    let method = "workspace/diagnostics/documents";
    let _documents = runtime.block_on(fake.manager.request(method, rmp_serde::to_vec(&())?))?;
    assert!(
        fake.replayed(settled)?.is_empty(),
        "a finished restore is never repeated"
    );
    Ok(())
}

/// The baseline: a compiler that loads every buffer.
#[test]
fn a_respawn_replays_every_open_buffer() -> Result<()> {
    let host = &Host::default();
    restores_past(host, &[])
}

/// A buffer in a folder deleted since it was opened, such as a scratch file a
/// finished test left open, is one the restored compiler cannot load. Its
/// refusal failed the restore, which respawned the compiler and replayed the
/// same buffer again: on Windows CI the C# compiler respawned 64 times and
/// every later request timed out.
#[test]
fn a_respawn_skips_the_first_buffer_the_compiler_refuses() -> Result<()> {
    let host = &Host::default();
    restores_past(host, &[0])
}

#[test]
fn a_respawn_skips_a_middle_buffer_the_compiler_refuses() -> Result<()> {
    let host = &Host::default();
    restores_past(host, &[1])
}

#[test]
fn a_respawn_skips_the_last_buffer_the_compiler_refuses() -> Result<()> {
    let host = &Host::default();
    restores_past(host, &[2])
}

#[test]
fn a_respawn_skips_every_buffer_the_compiler_refuses() -> Result<()> {
    let host = &Host::default();
    restores_past(host, &[0, 1, 2])
}

/// Only a refusal is skipped: a compiler that dies mid-replay leaves no
/// usable session, so the restore still fails and the session is dropped.
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_compiler_that_dies_mid_replay_still_fails_the_restore() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let dir = tempfile::tempdir()?;
    let (fake, _buffers) = holding_buffers(host, &runtime, dir.path(), &[1], |_| Fault::HangUp)?;
    let Err(failed) = respawn(&runtime, &fake) else {
        anyhow::bail!("a dead compiler is never a restored session");
    };
    assert!(
        format!("{failed:#}").contains("restore compiler workspace inputs"),
        "the restore itself fails: {failed:#}"
    );
    Ok(())
}

/// Answer one request as a freshly respawned compiler does; the workspaces it replayed.
fn respawn(runtime: &tokio::runtime::Runtime, fake: &Fake) -> Result<Vec<String>> {
    fake.manager.session.pending.store(true, Ordering::Release);
    let mark = fake.mark()?;
    let method = "workspace/diagnostics/documents";
    let _documents = runtime.block_on(fake.manager.request(method, rmp_serde::to_vec(&())?))?;
    fake.opened(mark)
}

/// A scratch solution that a scaffold or a test deletes stays remembered as the
/// selected workspace. Its restore can never succeed, and each failed restore
/// respawned the compiler again: on Windows CI the F# compiler respawned 99
/// times in two minutes and answered nothing.
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_respawn_replays_the_remembered_workspace_only_while_it_exists() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let fake = Fake::connect(host, &runtime, answering(empty()));
    let root = tempfile::tempdir()?;
    let scratch = root.path().join("Scratch.slnx");
    std::fs::write(&scratch, "<Solution />")?;
    let target = scratch.to_string_lossy().into_owned();
    let open = rmp_serde::to_vec(&target)?;
    let _opened = runtime.block_on(fake.manager.request("workspace/open", open))?;

    let restored = respawn(&runtime, &fake)?;
    assert_eq!(
        restored,
        std::slice::from_ref(&target),
        "a respawn restores the workspace it had"
    );
    std::fs::remove_file(&scratch)?;
    let deleted = respawn(&runtime, &fake)?;
    assert!(
        deleted.is_empty(),
        "a deleted workspace is never replayed: {deleted:?}"
    );
    std::fs::write(&scratch, "<Solution />")?;
    let returned = respawn(&runtime, &fake)?;
    assert_eq!(returned, [target], "and is restored again once it is back");
    Ok(())
}

/// One semantic request; the workspaces the compiler was offered while answering it.
fn pull(runtime: &tokio::runtime::Runtime, fake: &Fake) -> (Result<Vec<u8>>, Result<Vec<String>>) {
    let method = "workspace/diagnostics/documents";
    let mark = fake.mark();
    let answer = rmp_serde::to_vec(&())
        .map_err(anyhow::Error::from)
        .and_then(|payload| runtime.block_on(fake.manager.request(method, payload)));
    (answer, mark.and_then(|mark| fake.opened(mark)))
}

/// A remembered workspace the compiler refuses, such as a root that holds
/// several solutions, fails the restore and keeps the compiler. Dropping it
/// respawned a compiler that was refused exactly as the last one was: 36
/// respawns in three minutes, with every request between them failing.
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_refused_workspace_fails_the_restore_and_keeps_the_compiler() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let root = tempfile::tempdir()?;
    let target = root.path().to_string_lossy().into_owned();
    let refusing = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = Arc::clone(&refusing);
    let faults: Faults = Arc::new(move |method, _| {
        (method == "workspace/open" && flag.load(Ordering::Acquire))
            .then(|| Fault::Refuse("Found 2 solutions under the root".to_owned()))
    });
    let fake = Fake::connect_faulting(host, &runtime, LangId::CSharp, answering(empty()), faults);
    let open = rmp_serde::to_vec(&target)?;
    let _opened = runtime.block_on(fake.manager.request("workspace/open", open))?;
    refusing.store(true, Ordering::Release);
    fake.manager.session.pending.store(true, Ordering::Release);

    for attempt in 1..=3 {
        let (answer, offered) = pull(&runtime, &fake);
        let Err(refused) = answer else {
            anyhow::bail!("attempt {attempt}: a refused workspace is never a restored session");
        };
        let refused = format!("{refused:#}");
        assert!(
            refused.contains("restore compiler workspace inputs"),
            "attempt {attempt}: the restore itself fails: {refused}"
        );
        assert!(
            refused.contains("Found 2 solutions under the root"),
            "attempt {attempt}: the compiler's reason reaches the caller: {refused}"
        );
        assert_eq!(
            offered?,
            std::slice::from_ref(&target),
            "attempt {attempt}: the workspace is offered once"
        );
        let _pong = runtime
            .block_on(fake.manager.request("ping", Vec::new()))
            .with_context(|| format!("attempt {attempt}: the compiler is still connected"))?;
    }

    // The same compiler restores once it accepts the workspace, and only once.
    refusing.store(false, Ordering::Release);
    let (answer, offered) = pull(&runtime, &fake);
    let _documents = answer.context("the accepted workspace restores the session")?;
    assert_eq!(offered?, [target], "the workspace it refused is reopened");
    let (answer, offered) = pull(&runtime, &fake);
    let _documents = answer.context("a restored session answers")?;
    assert!(offered?.is_empty(), "a finished restore is never repeated");
    Ok(())
}

/// Drain every `sharplsp/loadProgress` `(solutionPath, language, phase)` queued on `rx`.
fn drain_progress(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::sidecar::manager::CompilerEvent>,
) -> Vec<(String, String, String)> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|event| match event {
            crate::sidecar::manager::CompilerEvent::LoadProgress(notice) => Some((
                notice.params["solutionPath"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                notice.params["language"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                notice.params["phase"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )),
            crate::sidecar::manager::CompilerEvent::Sidecar(_)
            | crate::sidecar::manager::CompilerEvent::Warm => None,
        })
        .collect()
}

/// A crash-recovered `workspace/open` streams `workspace/progress` steps on the wire
/// and MUST emit a terminal `ready` (or `failed`) `sharplsp/loadProgress` so the
/// editor's progress bar and hover notice never wedge forever. [PERF-PROGRESSIVE-LOAD]
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_respawn_closes_load_progress_on_workspace_replay_success_and_failure() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let root = tempfile::tempdir()?;
    let solution = root.path().join("Recovered.slnx");
    std::fs::write(&solution, "<Solution />")?;
    let target = solution.to_string_lossy().into_owned();

    // 1. Successful crash-recovery replay emits terminal `ready`.
    let fake = Fake::connect(host, &runtime, answering(empty()));
    let mut notifications = fake
        .manager
        .take_notification_receiver()
        .context("notification receiver")?;
    let _opened = runtime.block_on(
        fake.manager
            .request("workspace/open", rmp_serde::to_vec(&target)?),
    )?;
    assert_eq!(
        drain_progress(&mut notifications),
        Vec::<(String, String, String)>::new()
    );

    let restored = respawn(&runtime, &fake)?;
    assert_eq!(restored, std::slice::from_ref(&target));
    assert_eq!(
        drain_progress(&mut notifications),
        vec![(target.clone(), "csharp".to_owned(), "ready".to_owned())],
        "successful crash replay must close loadProgress with ready"
    );

    // 2. Deleted workspace skips replay and emits no stray loadProgress.
    std::fs::remove_file(&solution)?;
    assert_eq!(respawn(&runtime, &fake)?, Vec::<String>::new());
    assert_eq!(
        drain_progress(&mut notifications),
        Vec::<(String, String, String)>::new(),
        "skipped replay must emit no loadProgress"
    );

    // 3. Failed crash-recovery replay emits terminal `failed`.
    std::fs::write(&solution, "<Solution />")?;
    let fail_open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = Arc::clone(&fail_open);
    let faults: Faults = Arc::new(move |method, _| {
        (method == "workspace/open" && flag.load(Ordering::Acquire))
            .then(|| Fault::Refuse("restore failed".to_owned()))
    });
    let failing =
        Fake::connect_faulting(host, &runtime, LangId::FSharp, answering(empty()), faults);
    let mut failing_rx = failing
        .manager
        .take_notification_receiver()
        .context("failing notification receiver")?;
    let _opened = runtime.block_on(
        failing
            .manager
            .request("workspace/open", rmp_serde::to_vec(&target)?),
    )?;
    fail_open.store(true, Ordering::Release);
    assert!(respawn(&runtime, &failing).is_err());
    assert_eq!(
        drain_progress(&mut failing_rx),
        vec![(target, "fsharp".to_owned(), "failed".to_owned())],
        "failed crash replay must close loadProgress with failed"
    );
    Ok(())
}
