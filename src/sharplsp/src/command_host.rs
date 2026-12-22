//! The plumbing every library the host mounts behind `workspace/executeCommand`
//! shares: a command takes exactly one params object, every request gets exactly
//! one response, and `$/cancelRequest` ends an in-flight request with the
//! protocol's cancelled code. Used by the profiler ([PROFILER-SHARED-LIBRARY-HOST])
//! and the verification engine ([VERIFY-ARCHITECTURE-LSP]).

use std::collections::HashMap;
use std::future::Future;

use lsp_server::{Message, RequestId, Response};
use serde_json::Value;
use tokio::sync::oneshot;
use tracing::{debug, warn};

/// JSON-RPC code of a cancelled request.
const REQUEST_CANCELLED: i32 = -32800;

/// The JSON-RPC code and message a failed command answers with.
pub type CommandError = (i32, String);

/// Cancellation senders of in-flight requests, pruned as they finish.
#[derive(Default)]
pub struct InFlight(HashMap<RequestId, oneshot::Sender<()>>);

impl InFlight {
    /// Track `id`; the receiver fires when the client cancels it.
    pub fn track(&mut self, id: &RequestId) -> oneshot::Receiver<()> {
        self.0.retain(|_, cancel| !cancel.is_closed());
        let (cancel, cancelled) = oneshot::channel();
        drop(self.0.insert(id.clone(), cancel));
        cancelled
    }

    /// Consume a `$/cancelRequest`; unknown and completed IDs are harmless.
    pub fn cancel(&mut self, params: &Value) {
        let Some(id) = params
            .get("id")
            .and_then(|id| serde_json::from_value(id.clone()).ok())
        else {
            return;
        };
        if let Some(cancel) = self.0.remove(&id) {
            cancel.send(()).unwrap_or_default();
        }
    }
}

/// A library error as the JSON-RPC code and message its command answers with.
pub fn command_error(code: i64, message: String) -> CommandError {
    (i32::try_from(code).unwrap_or(-32000), message)
}

/// A routed command: its request ID, a label for logs, and its one params object
/// or why its arguments were refused.
pub struct Call<'a> {
    /// The request being answered.
    pub id: &'a RequestId,
    /// Names the command in logs and in the cancelled message.
    pub label: &'static str,
    /// The params object, or why the arguments are not one.
    pub arguments: Result<Value, &'static str>,
}

impl<'a> Call<'a> {
    /// The call for request `id`, labelled `label` in logs.
    pub const fn new(
        id: &'a RequestId,
        label: &'static str,
        arguments: Result<Value, &'static str>,
    ) -> Self {
        Self {
            id,
            label,
            arguments,
        }
    }
}

/// `call`'s params; refused arguments are answered at once with `refuse`'s error.
pub fn accept(
    call: Call<'_>,
    refuse: impl FnOnce(&'static str) -> CommandError,
    sender: &crossbeam_channel::Sender<Message>,
) -> Option<Value> {
    call.arguments
        .inspect_err(|reason| {
            warn!(label = call.label, reason, "command refused");
            let (code, message) = refuse(reason);
            send(
                sender,
                Response::new_err(call.id.clone(), code, message),
                call.label,
            );
        })
        .ok()
}

impl InFlight {
    /// Answer `id` with `work` on `runtime`, cancellable by `$/cancelRequest`.
    pub fn spawn<F>(
        &mut self,
        id: &RequestId,
        label: &'static str,
        work: F,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) where
        F: Future<Output = Result<Value, CommandError>> + Send + 'static,
    {
        let cancelled = self.track(id);
        drop(runtime.spawn(respond(id.clone(), label, work, cancelled, sender.clone())));
    }
}

/// The command name and its one params object (`{}` when the argument list is
/// absent), or why the arguments are not exactly one params object.
pub fn command_call(params: &Value) -> Option<(&str, Result<Value, &'static str>)> {
    let command = params.get("command")?.as_str()?;
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => Ok(Value::Object(serde_json::Map::new())),
        Some(Value::Array(list)) => match list.as_slice() {
            [object @ Value::Object(_)] => Ok(object.clone()),
            [_] => Err("the params argument must be a JSON object"),
            _ => Err("a command takes exactly one argument, its params object"),
        },
        Some(_) => Err("a command's arguments must be a list of one params object"),
    };
    Some((command, arguments))
}

/// Send `response`, logging when the connection is already gone.
pub fn send(sender: &crossbeam_channel::Sender<Message>, response: Response, label: &str) {
    if sender.send(Message::Response(response)).is_err() {
        warn!(label, "command response dropped: connection closed");
    }
}

/// Answer `id` with exactly one response once `work` finishes or the client cancels it.
pub async fn respond<F>(
    id: RequestId,
    label: &'static str,
    work: F,
    mut cancelled: oneshot::Receiver<()>,
    sender: crossbeam_channel::Sender<Message>,
) where
    F: Future<Output = Result<Value, CommandError>>,
{
    let started = std::time::Instant::now();
    let response = tokio::select! {
        biased;
        _ = &mut cancelled => Response::new_err(id, REQUEST_CANCELLED, format!("{label} cancelled")),
        result = work => match result {
            Ok(value) => Response::new_ok(id, value),
            Err((code, message)) => Response::new_err(id, code, message),
        },
    };
    debug!(
        label,
        ms = started.elapsed().as_millis(),
        "command request finished"
    );
    send(&sender, response, label);
}

#[cfg(test)]
#[path = "command_host_tests.rs"]
mod tests;
