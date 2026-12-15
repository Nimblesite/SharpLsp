//! A code lens never holds up the user. A cold lens counts references across
//! every project, and the compiler answers one request at a time, so a hover
//! asked behind it waited for the whole count (#504). An interactive request
//! preempts the lens in flight; a lens nothing interrupts completes; and the
//! host's own polling never preempts one. [SHARPLSP-FEATURES-CODE-LENS]
use std::sync::Arc;

use anyhow::{Context, Result};
use lspkit::sidecar::cancellation::RequestCancelled;
use lspkit_server::CancellationToken;

use super::SidecarManager;
use super::test_compiler::{Compiler, polling_waits, preempts};
use crate::sidecar::protocol::Envelope;

/// A code lens asked for by `client`, as the code lens handler asks for one.
fn lens(
    manager: &Arc<SidecarManager>,
    client: &CancellationToken,
) -> tokio::task::JoinHandle<Result<Vec<u8>>> {
    let manager = Arc::clone(manager);
    let client = client.clone();
    tokio::spawn(async move {
        manager
            .request_cancellable("textDocument/codeLens", Vec::new(), Some(&client))
            .await
    })
}

/// A lens the compiler is counting when `asked` arrives; its result, and the request.
async fn counting(
    manager: &Arc<SidecarManager>,
    compiler: &mut Compiler,
    client: &CancellationToken,
) -> Result<(tokio::task::JoinHandle<Result<Vec<u8>>>, Envelope)> {
    let held = lens(manager, client);
    let request = compiler.request("the code lens").await?;
    Ok((held, request))
}

/// 1. A cold lens is still counting references when the user hovers: the hover
///    cancels exactly that lens before it waits, and is answered.
async fn a_hover_preempts_the_lens(
    manager: &Arc<SidecarManager>,
    compiler: &mut Compiler,
    client: &CancellationToken,
) -> Result<tokio::task::JoinHandle<Result<Vec<u8>>>> {
    let (held, lens_request) = counting(manager, compiler, client).await?;
    preempts(manager, compiler, "textDocument/hover", &lens_request).await?;
    Ok(held)
}

/// The preempted lens reads as cancelled, never as an empty success.
async fn assert_preempted(
    held: tokio::task::JoinHandle<Result<Vec<u8>>>,
    client: &CancellationToken,
) -> Result<()> {
    let preempted = held
        .await?
        .err()
        .context("a preempted lens is never an empty success")?;
    assert!(
        preempted.is::<RequestCancelled>(),
        "it reads as cancelled: {preempted:#}"
    );
    assert!(!client.is_cancelled(), "by the hover, not by its client");
    Ok(())
}

/// 2. The lens asked again, with nothing interrupting it, completes.
async fn an_uninterrupted_lens_completes(
    manager: &Arc<SidecarManager>,
    compiler: &mut Compiler,
    client: &CancellationToken,
) -> Result<()> {
    let (again, lens_request) = counting(manager, compiler, client).await?;
    compiler.answer(&lens_request, b"lenses").await?;
    assert_eq!(again.await??, b"lenses", "an uninterrupted lens completes");
    Ok(())
}

/// 3. The host's own diagnostics polling waits its turn instead.
async fn polling_never_preempts(
    manager: &Arc<SidecarManager>,
    compiler: &mut Compiler,
    client: &CancellationToken,
) -> Result<()> {
    let (polled, lens_request) = counting(manager, compiler, client).await?;
    polling_waits(manager, compiler, &lens_request, b"lenses").await?;
    assert_eq!(polled.await??, b"lenses", "the lens completes");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interactive_request_preempts_the_code_lens_in_flight() -> Result<()> {
    let (manager, mut compiler) = Compiler::attach(None).await?;
    let client = CancellationToken::new();
    let held = a_hover_preempts_the_lens(&manager, &mut compiler, &client).await?;
    assert_preempted(held, &client).await?;
    an_uninterrupted_lens_completes(&manager, &mut compiler, &client).await?;
    polling_never_preempts(&manager, &mut compiler, &client).await
}

/// A hover does not begin with a document request: the host first hands the
/// F# compiler the open C# buffers. The lens must yield when the hover
/// arrives, not when its own request finally reaches the compiler, or the
/// hover waits out the whole count behind that first exchange.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_arriving_request_preempts_the_lens_before_its_first_exchange() -> Result<()> {
    let (manager, mut compiler) = Compiler::attach(None).await?;
    let client = CancellationToken::new();

    // 1. The host's polling arrives while a lens counts: the lens goes on.
    let (held, counted) = counting(&manager, &mut compiler, &client).await?;
    manager.yield_to("workspace/diagnostics/documents");
    anyhow::ensure!(compiler.hears_no_notice().await, "polling preempts nothing");

    // 2. A hover arrives: the lens is cancelled before the hover asks anything.
    manager.yield_to("textDocument/hover");
    compiler.cancels(&counted).await?;
    compiler.answer(&counted, b"").await?;
    assert_preempted(held, &client).await?;

    // 3. Its preliminary exchange, which is no document request, is served at
    //    once: nothing is left in front of it.
    let preliminary = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.request("workspace/csharpBuffers", Vec::new()).await })
    };
    let asked = compiler.request("the buffers").await?;
    anyhow::ensure!(
        asked.method.as_deref() == Some("workspace/csharpBuffers"),
        "the buffers"
    );
    compiler.answer(&asked, b"handed").await?;
    anyhow::ensure!(preliminary.await?? == b"handed", "answered in its turn");
    Ok(())
}

/// Interactive hover preempts in-flight `workspace/diagnostics` and
/// `workspace/diagnostics/project`, polling never does, and shutdown cancels an
/// in-flight diagnostic check instead of stalling (#681).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interactive_request_preempts_in_flight_diagnostics_and_shutdown_cancels_them()
-> Result<()> {
    let (manager, mut compiler) = Compiler::attach(None).await?;
    for method in ["workspace/diagnostics", "workspace/diagnostics/project"] {
        let client = CancellationToken::new();
        let held = {
            let manager = Arc::clone(&manager);
            let client = client.clone();
            tokio::spawn(async move {
                manager
                    .request_cancellable(method, Vec::new(), Some(&client))
                    .await
            })
        };
        let in_flight = compiler.request(method).await?;
        preempts(&manager, &mut compiler, "textDocument/hover", &in_flight).await?;
        assert_preempted(held, &client).await?;
    }

    // Polling waits behind diagnostics instead of preempting them.
    let client = CancellationToken::new();
    let held = {
        let manager = Arc::clone(&manager);
        let client = client.clone();
        tokio::spawn(async move {
            manager
                .request_cancellable("workspace/diagnostics", Vec::new(), Some(&client))
                .await
        })
    };
    let in_flight = compiler.request("workspace/diagnostics").await?;
    polling_waits(&manager, &mut compiler, &in_flight, b"diags").await?;
    anyhow::ensure!(
        held.await?? == b"diags",
        "polling did not preempt diagnostics"
    );

    // Shutdown cancels an in-flight diagnostic check and gets acknowledged.
    let held = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move {
            manager
                .request_cancellable("workspace/diagnostics", Vec::new(), None)
                .await
        })
    };
    let in_flight = compiler.request("workspace/diagnostics").await?;
    let stopping = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.shutdown().await })
    };
    compiler.cancels(&in_flight).await?;
    compiler.answer(&in_flight, b"").await?;
    let shutdown_req = compiler.request("shutdown").await?;
    anyhow::ensure!(
        shutdown_req.method.as_deref() == Some("shutdown"),
        "expected shutdown request"
    );
    compiler
        .answer(&shutdown_req, &rmp_serde::to_vec("ok")?)
        .await?;
    stopping.await?;
    anyhow::ensure!(held.await?.is_err(), "shutdown cancelled diagnostics");
    Ok(())
}

/// Passive editor decorations fired automatically after every edit
/// (`documentHighlight`, `semanticTokens`, `inlayHint`, `codeAction`, etc.)
/// must wait their turn behind `workspace/diagnostics` instead of starving it,
/// while explicit user gestures and document edits still preempt diagnostics.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn passive_editor_requests_do_not_starve_in_flight_diagnostics() -> Result<()> {
    let (manager, mut compiler) = Compiler::attach(None).await?;
    let client = CancellationToken::new();
    let held = {
        let manager = Arc::clone(&manager);
        let client = client.clone();
        tokio::spawn(async move {
            manager
                .request_cancellable("workspace/diagnostics", Vec::new(), Some(&client))
                .await
        })
    };
    let in_flight = compiler.request("workspace/diagnostics").await?;

    for passive in [
        "textDocument/documentHighlight",
        "textDocument/semanticTokens/full",
        "textDocument/inlayHint",
        "textDocument/codeAction",
        "textDocument/documentSymbol",
        "textDocument/foldingRange",
    ] {
        manager.yield_to(passive);
        anyhow::ensure!(
            compiler.hears_no_notice().await,
            "{passive} must not preempt in-flight diagnostics"
        );
    }

    compiler.answer(&in_flight, b"clean").await?;
    anyhow::ensure!(
        held.await?? == b"clean",
        "diagnostics finished without starvation"
    );

    // Explicit interactive gestures and document edits still preempt diagnostics.
    for interactive in [
        "textDocument/hover",
        "textDocument/completion",
        "textDocument/definition",
        "textDocument/didChange",
    ] {
        let client = CancellationToken::new();
        let held = {
            let manager = Arc::clone(&manager);
            let client = client.clone();
            tokio::spawn(async move {
                manager
                    .request_cancellable("workspace/diagnostics", Vec::new(), Some(&client))
                    .await
            })
        };
        let in_flight = compiler.request("workspace/diagnostics").await?;
        preempts(&manager, &mut compiler, interactive, &in_flight).await?;
        assert_preempted(held, &client).await?;
    }
    Ok(())
}

/// A document diagnostic pull (`workspace/diagnostics`) preempts an in-flight
/// code lens so post-edit red squiggles never queue behind a cold reference
/// count, while a code lens or project scan arriving during diagnostics waits
/// its turn without livelock (#692).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn document_diagnostics_preempt_in_flight_code_lens_without_livelock() -> Result<()> {
    let (manager, mut compiler) = Compiler::attach(None).await?;
    let client = CancellationToken::new();

    // 1. A code lens is in flight when document diagnostics arrive: the lens yields.
    let (held_lens, lens_request) = counting(&manager, &mut compiler, &client).await?;
    preempts(
        &manager,
        &mut compiler,
        "workspace/diagnostics",
        &lens_request,
    )
    .await?;
    assert_preempted(held_lens, &client).await?;

    // 2. While document diagnostics are in flight, a re-requested code lens waits.
    let diag_client = CancellationToken::new();
    let held_diag = {
        let manager = Arc::clone(&manager);
        let diag_client = diag_client.clone();
        tokio::spawn(async move {
            manager
                .request_cancellable("workspace/diagnostics", Vec::new(), Some(&diag_client))
                .await
        })
    };
    let in_flight = compiler.request("workspace/diagnostics").await?;
    manager.yield_to("textDocument/codeLens");
    anyhow::ensure!(
        compiler.hears_no_notice().await,
        "code lens must not preempt in-flight document diagnostics"
    );
    compiler.answer(&in_flight, b"fresh-diags").await?;
    anyhow::ensure!(
        held_diag.await?? == b"fresh-diags",
        "diagnostics complete without starvation"
    );

    // 3. Background project diagnostics never preempt an active code lens.
    let (held_lens, lens_request) = counting(&manager, &mut compiler, &client).await?;
    manager.yield_to("workspace/diagnostics/project");
    anyhow::ensure!(
        compiler.hears_no_notice().await,
        "project-wide background scan must not preempt code lens"
    );
    compiler.answer(&lens_request, b"lenses").await?;
    anyhow::ensure!(
        held_lens.await?? == b"lenses",
        "lens finishes uninterrupted"
    );
    Ok(())
}
