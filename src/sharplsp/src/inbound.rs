//! Inbound message routing for the main LSP loop — the shutdown fast path and
//! diagnostic request wiring. Implements [SHARPLSP-ARCHITECTURE-TIERS].

use std::sync::Arc;

use anyhow::Result;
use lsp_server::{Connection, Message, Notification, Response};
use lsp_types::request::{Request as _, Shutdown};
use tracing::{info, warn};

use crate::host_state::Host;
use crate::pull_diagnostics;
use crate::sidecar::manager::SidecarManager;

/// The loop-internal marker that stands in for a `shutdown` the fast path
/// has already answered.
pub(crate) const SHUTDOWN_ANSWERED: &str = "sharplsp/shutdownAnswered";

/// Mount diagnostic request work separately from the foreground LSP loop.
pub(crate) fn diagnostic_requests(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    engines: [Option<&Arc<SidecarManager>>; 2],
    connection: &Connection,
) -> pull_diagnostics::requests::Requests {
    pull_diagnostics::requests::Requests::new(host, runtime, engines, connection.sender.clone())
}

/// Answer `shutdown` the moment it arrives, ahead of whatever the loop is
/// busy with. Implements [SHARPLSP-ARCHITECTURE-TIERS].
///
/// The loop dispatches one message at a time and a semantic request holds it
/// for the sidecar's whole round trip, so a `shutdown` queued behind one waited
/// that long. vscode-languageclient gives a server two seconds to answer before
/// it declares the stop failed and abandons the restart the user asked for —
/// on a Windows agent an F# check ran past that and left the client dead.
/// LSP 3.17 asks the server to answer `shutdown` and accept no further work;
/// the answer does not have to wait for work already in flight. This thread
/// reads the client stream ahead of the loop, answers `shutdown` itself, and
/// hands the loop [`SHUTDOWN_ANSWERED`] in its place so the loop still refuses
/// everything that follows.
///
/// Also returns a sender into the loop's queue for other internal notices, such
/// as a changed configuration file ([CONFIG-RESOLUTION-LIVE]).
pub(crate) fn inbound_with_inputs(
    host: &Host,
    connection: &Connection,
    cancellation: lspkit_server::CancellationHandle,
) -> Result<(
    crossbeam_channel::Receiver<Message>,
    crossbeam_channel::Sender<Message>,
)> {
    let (inbound, inputs) = spawn_shutdown_fast_path(host, connection, cancellation.clone());
    pull_diagnostics::state::connect_inputs(host, inputs.clone(), cancellation)?;
    Ok((inbound, inputs))
}

/// Let the diagnostics engine see every inbound message before the main loop
/// does: a queued edit may wait for a request's IPC, and `$/cancelRequest` must
/// cancel at once. [DIAG-ANALYSIS-CANCELLATION]
fn observe_for_diagnostics(
    host: &Host,
    cancellation: &lspkit_server::CancellationHandle,
    msg: &Message,
) {
    match msg {
        Message::Request(request) => {
            if let Err(error) =
                pull_diagnostics::requests::Requests::observe(host, cancellation, request)
            {
                warn!(%error, "Diagnostic request interest unavailable");
            }
        }
        Message::Notification(notification) => {
            pull_diagnostics::requests::Requests::changed(host, cancellation, notification);
            if notification.method == "$/cancelRequest" {
                cancellation.cancel_request(&notification.params);
            }
        }
        Message::Response(_) => {}
    }
}

/// Take what the host's own requests wait on off the stream here, since the
/// loop may be the one waiting: the editor's answers to them, and its
/// cancellation of their progress. [LSP-OUTBOUND] [FIXALL-LSP]
fn answers_the_host(host: &Host, msg: &Message) -> bool {
    match msg {
        Message::Response(response) => crate::client_requests::deliver(host, response),
        Message::Notification(notification)
            if notification.method == crate::code_actions::progress::PROGRESS_CANCEL =>
        {
            crate::code_actions::progress::cancel(host, &notification.params)
        }
        Message::Request(_) | Message::Notification(_) => false,
    }
}

/// Answer `shutdown` here, ahead of whatever the main loop is busy with, and
/// hand the loop a [`SHUTDOWN_ANSWERED`] marker instead; every other message
/// passes through. `None` once the client stream is gone.
fn answer_shutdown(msg: Message, outbound: &crossbeam_channel::Sender<Message>) -> Option<Message> {
    match msg {
        Message::Request(req) if req.method == Shutdown::METHOD => {
            info!("Shutdown request received");
            let resp = Response::new_ok(req.id, serde_json::Value::Null);
            outbound.send(Message::Response(resp)).ok()?;
            Some(Message::Notification(Notification::new(
                SHUTDOWN_ANSWERED.to_string(),
                serde_json::Value::Null,
            )))
        }
        other => Some(other),
    }
}

/// Read client messages while the foreground handler is occupied.
fn spawn_shutdown_fast_path(
    host: &Host,
    connection: &Connection,
    cancellation: lspkit_server::CancellationHandle,
) -> (
    crossbeam_channel::Receiver<Message>,
    crossbeam_channel::Sender<Message>,
) {
    let (to_loop, from_client) = crossbeam_channel::unbounded();
    let inbound = connection.receiver.clone();
    let outbound = connection.sender.clone();
    let inputs = to_loop.clone();
    // The thread ends with the client stream; nothing waits on it.
    let host = host.clone();
    drop(std::thread::spawn(move || {
        for msg in &inbound {
            if answers_the_host(&host, &msg) {
                continue;
            }
            observe_for_diagnostics(&host, &cancellation, &msg);
            let Some(forwarded) = answer_shutdown(msg, &outbound) else {
                break;
            };
            if to_loop.send(forwarded).is_err() {
                break;
            }
        }
        // [SHARPLSP-ARCHITECTURE-TIERS] Input watchers retain the queue sender after EOF.
        // End the protocol explicitly rather than waiting for their senders to drop.
        let exit = Notification::new("exit".to_string(), serde_json::Value::Null);
        let _closed = to_loop.send(Message::Notification(exit));
    }));
    (from_client, inputs)
}
