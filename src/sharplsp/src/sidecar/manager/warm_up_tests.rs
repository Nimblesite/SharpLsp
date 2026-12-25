//! The F# compiler warms every project after a workspace opens, one request
//! per project. An interactive request preempts the warm-up like any
//! background work, and the walk retries that same project after a pause; a
//! newer open starts the walk again from the first project; and a compiler
//! that is not F#'s never warms. Edits that settle start the walk again, and
//! that walk's end refreshes the lenses. [SHARPLSP-FEATURES-WARM-UP]
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use tokio::sync::mpsc::UnboundedReceiver;

use super::test_compiler::{Compiler, polling_waits, preempts};
use super::warm_up::WARM_UP;
use super::{CompilerEvent, SidecarManager};
use crate::sidecar::protocol::Envelope;
use crate::tree_sitter_parse::LangId;

/// How long these tests let edits rest: the shipped rule on a shorter clock.
const SETTLE: Duration = Duration::from_secs(1);

/// `language`'s compiler, whose manager runs the warm-up, after one open.
async fn opened(language: LangId) -> Result<(Arc<SidecarManager>, Compiler)> {
    let (manager, compiler) = Compiler::attach(Some(language)).await?;
    drop(tokio::spawn(Arc::clone(&manager).start_warm_up(SETTLE)));
    manager.workspace_opened();
    Ok((manager, compiler))
}

/// The warm-up's next request, which must be for project `index`.
async fn expect_warm(compiler: &mut Compiler, index: usize) -> Result<Envelope> {
    let request = compiler
        .request(&format!("the warm-up of project {index}"))
        .await?;
    assert_eq!(
        request.method.as_deref(),
        Some(WARM_UP),
        "a warm-up request"
    );
    assert_eq!(
        rmp_serde::from_slice::<usize>(&request.payload)?,
        index,
        "for project {index}"
    );
    Ok(request)
}

/// Answer a warm-up request: the compiler holds `total` projects.
async fn warmed(compiler: &mut Compiler, request: &Envelope, total: usize) -> Result<()> {
    compiler.answer(request, &rmp_serde::to_vec(&total)?).await
}

/// The warm-up of project `index`, answered: the compiler holds `total`.
async fn warms(compiler: &mut Compiler, index: usize, total: usize) -> Result<()> {
    let request = expect_warm(compiler, index).await?;
    warmed(compiler, &request, total).await
}

/// The walk's last warm-up, after which it asks nothing more.
async fn finishes(compiler: &mut Compiler, index: usize, total: usize) -> Result<()> {
    warms(compiler, index, total).await?;
    ensure!(
        compiler.stays_quiet().await,
        "a warm workspace asks nothing more"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_opened_workspace_warms_each_project_and_a_hover_preempts_the_walk() -> Result<()> {
    let (manager, mut compiler) = opened(LangId::FSharp).await?;

    // 1. The walk warms project 0 of the three the compiler holds.
    warms(&mut compiler, 0, 3).await?;

    // 2. A hover preempts project 1's warm-up; the walk then retries project 1.
    let second = expect_warm(&mut compiler, 1).await?;
    preempts(&manager, &mut compiler, "textDocument/hover", &second).await?;
    warms(&mut compiler, 1, 3).await?;

    // 3. Project 2 completes the walk, and nothing more is asked.
    finishes(&mut compiler, 2, 3).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_newer_open_restarts_the_walk_and_other_compilers_never_warm() -> Result<()> {
    // 1. An open while project 0 warms abandons the walk for the newer one.
    let (manager, mut compiler) = opened(LangId::FSharp).await?;
    let first = expect_warm(&mut compiler, 0).await?;
    manager.workspace_opened();
    warmed(&mut compiler, &first, 2).await?;

    // 2. The newer walk starts again from project 0, its only project.
    finishes(&mut compiler, 0, 1).await?;

    // 3. The C# compiler never warms.
    let (_csharp, mut roslyn) = opened(LangId::CSharp).await?;
    ensure!(roslyn.stays_quiet().await, "only the F# compiler warms");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_diagnostic_pull_preempts_the_warm_up_and_the_hosts_polling_never_does() -> Result<()> {
    let (manager, mut compiler) = opened(LangId::FSharp).await?;

    // 1. The host's own polling waits its turn behind project 0's warm-up.
    let first = expect_warm(&mut compiler, 0).await?;
    polling_waits(
        &manager,
        &mut compiler,
        &first,
        &rmp_serde::to_vec(&2_usize)?,
    )
    .await?;

    // 2. A diagnostics pull preempts project 1's warm-up and is answered.
    let second = expect_warm(&mut compiler, 1).await?;
    preempts(&manager, &mut compiler, "workspace/diagnostics", &second).await?;

    // 3. The walk retries project 1 and completes.
    finishes(&mut compiler, 1, 2).await
}

/// Shutting down while a project warms must not wait out the warm-up: the
/// compiler would never be asked to stop and would be killed instead.
/// [SIDECAR-SHUTDOWN-PROTOCOL]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_preempts_the_warm_up_in_flight_and_is_acknowledged() -> Result<()> {
    let (manager, mut compiler) = opened(LangId::FSharp).await?;

    // 1. The walk is warming project 0, and the compiler has not answered.
    let warming = expect_warm(&mut compiler, 0).await?;

    // 2. The host shuts down: the warm-up is cancelled at once.
    let stopping = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.shutdown().await })
    };
    compiler.cancels(&warming).await?;
    compiler.answer(&warming, b"").await?;

    // 3. The compiler is then asked to stop, and its acknowledgement ends the
    //    shutdown.
    let stop = compiler.request("the shutdown request").await?;
    ensure!(stop.method.as_deref() == Some("shutdown"), "asked to stop");
    ensure!(stop.id != warming.id, "its own request");
    compiler.answer(&stop, &rmp_serde::to_vec("ok")?).await?;
    stopping.await?;
    ensure!(manager.is_shutting_down(), "the manager is stopping");
    // The host closed its side: the walk asked for nothing more.
    let more = compiler.request("anything after the shutdown").await;
    ensure!(more.is_err(), "a stopping compiler is asked nothing more");
    Ok(())
}

/// The next event the manager sends the host, within the harness's patience.
async fn next_event(events: &mut UnboundedReceiver<CompilerEvent>) -> Result<CompilerEvent> {
    let event = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
    event?.context("the manager's event channel closed")
}

/// An edit leaves the F# readers answering from their last check (#314): once
/// the edits settle the walk warms every project again, an edit meanwhile
/// starts it over, and only a finished walk asks the editor for its lenses.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_warms_the_workspace_again_once_it_settles_and_then_refreshes_the_lenses()
-> Result<()> {
    let (manager, mut compiler) = opened(LangId::FSharp).await?;
    let mut events = manager
        .take_notification_receiver()
        .context("the event channel")?;

    // 1. The walk an open starts refreshes nothing: the lenses were never stale.
    warms(&mut compiler, 0, 2).await?;
    finishes(&mut compiler, 1, 2).await?;
    ensure!(
        events.try_recv().is_err(),
        "an open's walk refreshes nothing"
    );

    // 2. Two edits in a row: nothing is warmed until they settle, then the
    //    walk starts again from the first project.
    manager.buffer_handed_over();
    manager.buffer_handed_over();
    ensure!(
        compiler.stays_quiet().await,
        "the walk waits for the edits to settle"
    );
    let first = expect_warm(&mut compiler, 0).await?;

    // 3. An edit while project 0 warms abandons that walk; nothing is
    //    refreshed, and the walk starts over once the edit settles.
    manager.buffer_handed_over();
    warmed(&mut compiler, &first, 2).await?;
    ensure!(compiler.stays_quiet().await, "the newer edit settles first");
    ensure!(
        events.try_recv().is_err(),
        "an abandoned walk refreshes nothing"
    );
    warms(&mut compiler, 0, 2).await?;
    finishes(&mut compiler, 1, 2).await?;

    // 4. The finished walk asks for the lenses again, once.
    let refreshed = next_event(&mut events).await?;
    ensure!(
        matches!(refreshed, CompilerEvent::Warm),
        "the lenses are refreshed"
    );
    ensure!(events.try_recv().is_err(), "once per finished walk");

    // 5. A C# compiler's edits never warm anything.
    let (csharp, mut roslyn) = opened(LangId::CSharp).await?;
    csharp.buffer_handed_over();
    ensure!(roslyn.stays_quiet().await, "only the F# compiler warms");
    Ok(())
}

/// An edit that lands while the open's own walk still runs is the usual case
/// on a large solution: the walk starts over once the edit settles, and its
/// end refreshes the lenses although no walk had finished before it (#314).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_during_the_opens_walk_refreshes_the_lenses_when_the_walk_finishes() -> Result<()> {
    let (manager, mut compiler) = opened(LangId::FSharp).await?;
    let mut events = manager
        .take_notification_receiver()
        .context("the event channel")?;

    // 1. The open's walk is on its first project when the edit lands: that
    //    walk is abandoned and refreshes nothing.
    let first = expect_warm(&mut compiler, 0).await?;
    manager.buffer_handed_over();
    warmed(&mut compiler, &first, 2).await?;
    ensure!(compiler.stays_quiet().await, "the edit settles first");
    ensure!(
        events.try_recv().is_err(),
        "an abandoned walk refreshes nothing"
    );

    // 2. The walk that follows the edit finishes: the lenses are refreshed, once.
    warms(&mut compiler, 0, 2).await?;
    finishes(&mut compiler, 1, 2).await?;
    let refreshed = next_event(&mut events).await?;
    ensure!(
        matches!(refreshed, CompilerEvent::Warm),
        "the lenses are refreshed after the first finished walk"
    );
    ensure!(events.try_recv().is_err(), "once per finished walk");

    // 3. A newer open with no edit since: its walk refreshes nothing.
    manager.workspace_opened();
    warms(&mut compiler, 0, 2).await?;
    finishes(&mut compiler, 1, 2).await?;
    ensure!(
        events.try_recv().is_err(),
        "an open's walk with no edit since refreshes nothing"
    );
    Ok(())
}
