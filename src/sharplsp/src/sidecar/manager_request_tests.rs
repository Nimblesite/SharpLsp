//! What becomes of a request when its compiler hangs, dies or answers wrongly.

#![expect(
    clippy::panic_in_result_fn,
    reason = "test code — panics are the correct failure mode; returning Err \
              instead would hide which condition broke"
)]

use super::*;
use anyhow::Result;
use std::path::PathBuf;

/// A wedged sidecar (accepts the request, never answers) must fail the
/// request within its budget and poison the transport so the next request
/// respawns a clean process — not hang the LSP main loop forever.
/// Implements [SHARPLSP-ARCHITECTURE-SIDECARS-TIMEOUT].
#[tokio::test]
async fn request_times_out_and_poisons_the_transport() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "unused-command", vec![], "unused-endpoint");
    // In-memory pipe standing in for a sidecar that never responds. Keep
    // the far end alive — dropping it would EOF the stream and take the
    // "closed connection" path instead of the timeout path.
    let (host_side, _wedged_sidecar_side) = tokio::io::duplex(1024);
    *manager.transport.lock().await = Some(FramedTransport::from_stream(host_side));

    let result = manager
        .request_with_budget("ping", Vec::new(), Duration::from_millis(100))
        .await;

    assert!(result.is_err(), "wedged sidecar must not hang the request");
    assert!(
        manager.transport.lock().await.is_none(),
        "timed-out transport must be dropped so the next request respawns"
    );
}

/// A compiler can die after its process was seen running and before the request is
/// written. It never received that request, so the request goes to a new compiler,
/// once; one it did receive may have been acted on, and is never sent again.
/// Models `retryStep` in `src/proofs/SidecarProtocol.lean`. Tests [SIDECAR-RECOVERY-EXITED].
#[tokio::test]
async fn only_a_request_the_dead_compiler_never_received_goes_to_a_new_one() {
    let host = &Host::default();
    for (method, received) in [
        ("solution/read", false),
        ("textDocument/hover", false),
        ("solution/read", true),
        ("textDocument/hover", true),
    ] {
        let manager = SidecarManager::new(host, "test", "unused-command", vec![], "unused");
        let (held, far_end) = tokio::io::duplex(1024);
        *manager.transport.lock().await = Some(FramedTransport::from_stream(held));
        let dying = async move {
            if received {
                let mut compiler = FramedTransport::from_stream(far_end);
                let _request = compiler.read_envelope().await;
            }
        };
        let asked = manager.request(method, Vec::new());
        let error = if received {
            tokio::join!(asked, dying).0
        } else {
            dying.await;
            asked.await
        };
        let error = format!("{:#}", error.expect_err("no compiler can start here"));
        assert_eq!(
            manager.spawn_retry_after.lock().await.is_some(),
            !received,
            "{method}, received: {received}: a new compiler was started, or was not: {error}"
        );
        assert_eq!(
            error.contains("sidecar closed connection"),
            received,
            "{error}"
        );
        assert!(
            !error.contains("write frame"),
            "never the dead pipe's error: {error}"
        );
        assert!(
            manager.transport.lock().await.is_none(),
            "the dead pipe is gone"
        );
    }
}

/// GitHub #151: two hosts (e.g. two editor windows) on the same workspace
/// must not compute the same IPC endpoint — on Windows the second sidecar
/// finds the single-instance pipe name taken and dies before READY; on
/// Unix it silently deletes and steals the live socket.
#[test]
fn same_workspace_managers_get_distinct_ipc_endpoints() {
    let host = &Host::default();
    let first = SidecarManager::csharp(host, &PathBuf::from("/workspace"));
    let second = SidecarManager::csharp(host, &PathBuf::from("/workspace"));
    assert_ne!(
        first.socket_path, second.socket_path,
        "managers for the same workspace must get unique IPC endpoints (GitHub #151)"
    );
}

/// GitHub #152: a spawn-time failure must engage the same backoff that
/// crash recovery uses — otherwise every semantic LSP request launches a
/// fresh doomed process with zero delay.
#[tokio::test]
async fn spawn_failure_suppresses_immediate_respawn_with_backoff() {
    let host = &Host::default();
    let missing = format!("sharplsp-missing-cmd-{}", std::process::id());
    let manager = SidecarManager::new(host, "test", &missing, vec![], "/tmp/sharplsp-backoff.sock");

    let first = manager.request("ping", Vec::new()).await.unwrap_err();
    assert!(
        !format!("{first:#}").contains("backoff"),
        "first attempt must surface the real spawn failure, got: {first:#}"
    );

    let second = manager.request("ping", Vec::new()).await.unwrap_err();
    assert!(
        format!("{second:#}").contains("backoff"),
        "an immediate respawn after a spawn failure must be suppressed \
         by backoff (GitHub #152), got: {second:#}"
    );
}

/// GitHub #150: when the sidecar dies before READY, the error must carry
/// the child's exit status and point at the sidecar log directory instead
/// of the bare "exited before READY" that made #110 undiagnosable.
#[cfg(unix)]
#[tokio::test]
async fn pre_ready_exit_reports_exit_status_and_log_hint() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "false", vec![], "/tmp/sharplsp-eof.sock");
    let err = manager.request("ping", Vec::new()).await.unwrap_err();
    let message = format!("{err:#}");
    assert!(
        message.contains("exit status"),
        "error must report the child's exit status (GitHub #150), got: {message}"
    );
    assert!(
        message.contains("sharplsp-logs"),
        "error must point at the sidecar log directory (GitHub #150), got: {message}"
    );
}

/// A missed health ping drops the wedged connection itself (the timeout
/// poisons it), and a queued request may connect a replacement before the
/// health loop's crash handling runs. That handling must leave the
/// replacement alone: tearing it down killed the healthy, just-restored
/// compiler and lost the live lint configuration it had been given (Windows
/// `diagnostics-sdk`, PR #632). The connection whose ping failed is still torn
/// down and backed off — a dead pipe drops nothing by itself.
/// Implements [SIDECAR-RECOVERY-BACKOFF] and [SIDECAR-IPC-TIMEOUT].
#[tokio::test]
async fn crash_handling_after_a_missed_ping_spares_the_replacement_connection() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "unused-command", vec![], "unused-endpoint");
    let (wedged, _silent_peer) = tokio::io::duplex(1024);
    *manager.transport.lock().await = Some(FramedTransport::from_stream(wedged));
    let checked = manager.connection();
    let missed = manager.health_check().await;
    assert!(
        missed.is_err(),
        "a sidecar that never answers fails its ping"
    );
    assert!(
        manager.transport.lock().await.is_none(),
        "the timed-out ping already dropped the wedged connection"
    );

    let (replacement, _live_peer) = tokio::io::duplex(1024);
    *manager.transport.lock().await = Some(FramedTransport::from_stream(replacement));
    let _previous = manager.connections.fetch_add(1, Ordering::AcqRel);
    manager.handle_crash(checked).await;
    assert!(
        manager.transport.lock().await.is_some(),
        "the replacement a request connected must survive the old ping's crash handling"
    );
    assert_eq!(
        *manager.backoff.lock().await,
        INITIAL_BACKOFF,
        "a live replacement is no crash: the backoff does not grow"
    );

    manager.handle_crash(manager.connection()).await;
    assert!(
        manager.transport.lock().await.is_none(),
        "the connection whose health check failed is torn down"
    );
    assert_eq!(
        *manager.backoff.lock().await,
        INITIAL_BACKOFF * 2,
        "and backed off before the next spawn"
    );
}

/// `[SIDECAR-IPC-CORRELATION]` (#164): a response carrying a wrong or missing
/// request ID — or a closed/broken stream — must poison and disconnect the
/// transport so no desynced frame can reach a later caller, whereas a compiler
/// refusal carrying the matching ID leaves the transport open.
#[tokio::test]
async fn response_id_mismatch_and_transport_fault_disconnect_while_refusal_stays_open() -> Result<()>
{
    enum ReplyKind {
        Eof,
        MissingId,
        Delta(u32),
    }

    async fn run_case(reply: ReplyKind, error: Option<&str>) -> (bool, bool) {
        let host = &Host::default();
        let manager = SidecarManager::new(host, "test", "unused", vec![], "unused");
        let (host_side, peer_side) = tokio::io::duplex(4096);
        *manager.transport.lock().await = Some(FramedTransport::from_stream(host_side));
        let peer_error = error.map(str::to_owned);
        let peer = tokio::spawn(async move {
            let mut peer_tx = FramedTransport::from_stream(peer_side);
            let Ok(Some(req)) = peer_tx.read_envelope().await else {
                return;
            };
            let id = match reply {
                ReplyKind::Eof => return,
                ReplyKind::MissingId => None,
                ReplyKind::Delta(delta) => Some(req.id.unwrap_or(0).wrapping_add(delta)),
            };
            let env = Envelope {
                id,
                method: None,
                payload: Vec::new(),
                error: peer_error,
            };
            drop(peer_tx.write_envelope(&env).await);
        });
        let result = manager.request("textDocument/hover", Vec::new()).await;
        drop(peer.await);
        let disconnected = manager.transport.lock().await.is_none();
        (result.is_err(), disconnected)
    }

    assert_eq!(
        run_case(ReplyKind::Delta(99), None).await,
        (true, true),
        "mismatched response ID must fail and disconnect transport"
    );
    assert_eq!(
        run_case(ReplyKind::MissingId, None).await,
        (true, true),
        "missing response ID must fail and disconnect transport"
    );
    assert_eq!(
        run_case(ReplyKind::Eof, None).await,
        (true, true),
        "EOF mid-exchange must fail and disconnect transport"
    );
    assert_eq!(
        run_case(ReplyKind::Delta(0), Some("refused")).await,
        (true, false),
        "correlated compiler refusal keeps transport open"
    );
    Ok(())
}

/// `[SIDECAR-HEALTH-ACTIVITY]` (#164): background health pings must never
/// preempt workspace warm-up.
#[test]
fn health_ping_never_preempts_workspace_warmup() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "unused", vec![], "unused");
    let warmup = manager
        .preemption
        .begin(warm_up::WARM_UP, None)
        .expect("WARM_UP is registered as background work");
    manager.preemption.preempt_for("ping");
    assert!(
        !warmup.token.is_cancelled(),
        "ping polling must not preempt workspace warm-up"
    );
}
