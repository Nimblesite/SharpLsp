//! Mounts the shared profiler in the `SharpLsp` host. Implements
//! [PROFILER-SHARED-LIBRARY-HOST].
//!
//! The library owns every profiling decision; this module only routes
//! `workspace/executeCommand` requests under the `sharplsp.lspProfiler.*`
//! prefix to [`ProfilerService`], answers with the protocol's JSON-RPC error
//! codes, forwards the service's notifications to the client, and honours
//! `$/cancelRequest` while an operation is in flight.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::profiler::dotnet::{DotNetConfig, DotNetRuntime};
use async_trait::async_trait;
use lsp_profiler::commands;
use lsp_profiler::{ProfilerConfig, ProfilerError, ProfilerEvents, ProfilerService};
use lsp_server::{Message, Notification, Request, RequestId, Response};
use serde_json::Value;
use tokio::sync::oneshot;
use tracing::{debug, info, warn};

/// The host prefix of every profiler command: `sharplsp.lspProfiler.<area>.<action>`.
pub const COMMAND_PREFIX: &str = "sharplsp";

/// JSON-RPC code of a cancelled request.
const REQUEST_CANCELLED: i32 = -32800;

/// Forwards the service's notifications to the editor.
#[derive(Debug)]
struct Events {
    /// The LSP connection's outbound channel.
    sender: crossbeam_channel::Sender<Message>,
}

#[async_trait]
impl ProfilerEvents for Events {
    async fn notify(&self, method: &'static str, params: Value) {
        let notification = Notification::new(method.to_owned(), params);
        if self
            .sender
            .send(Message::Notification(notification))
            .is_err()
        {
            warn!(method, "profiler notification dropped: connection closed");
        }
    }
}

/// The profiler: one service for the server's lifetime, built by the first
/// profiler command, because building it creates the export directory and a
/// workspace gets nothing it does not need ([SHARPLSP-WORKSPACE-FOOTPRINT]).
pub struct ProfilerHost {
    /// The workspace root the export directory resolves against.
    root: PathBuf,
    /// `[profiler].output_directory`, relative to `root`.
    output_directory: String,
    /// The shared service once mounted; cloned into every in-flight request task.
    service: Option<Arc<ProfilerService>>,
    /// Cancellation senders of in-flight requests, pruned as they finish.
    pending: HashMap<RequestId, oneshot::Sender<()>>,
}

impl ProfilerHost {
    /// A profiler whose artifacts go under `config.output_directory` resolved
    /// against `root`; nothing is built or written until its first command.
    pub fn mount(root: &std::path::Path, config: &crate::config::ProfilerConfig) -> Self {
        Self {
            root: root.to_path_buf(),
            output_directory: config.output_directory.clone(),
            service: None,
            pending: HashMap::new(),
        }
    }

    /// The service, built with the .NET runtime on first use.
    fn service(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) -> Arc<ProfilerService> {
        Arc::clone(self.service.get_or_insert_with(|| {
            let output_dir = super::artifacts::export_directory(&self.root, &self.output_directory);
            Arc::new(build_service(output_dir, sender.clone(), runtime))
        }))
    }

    /// Every `workspace/executeCommand` name the server advertises for the profiler.
    pub fn command_names() -> Vec<String> {
        commands::command_names(COMMAND_PREFIX)
    }

    /// Route a profiler `workspace/executeCommand`; false when `req` is not one.
    pub fn dispatch(
        &mut self,
        req: &Request,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) -> bool {
        if req.method != "workspace/executeCommand" {
            return false;
        }
        let Some((method, params)) = profiler_call(&req.params) else {
            return false;
        };
        if let Some(reason) = malformed_arguments(&req.params) {
            refuse(req.id.clone(), method, reason, sender);
            return true;
        }
        self.pending.retain(|_, cancel| !cancel.is_closed());
        let (cancel, cancelled) = oneshot::channel();
        drop(self.pending.insert(req.id.clone(), cancel));
        let service = self.service(runtime, sender);
        let (id, sender) = (req.id.clone(), sender.clone());
        drop(runtime.spawn(complete(service, id, method, params, cancelled, sender)));
        true
    }

    /// Consume a `$/cancelRequest`; unknown and completed IDs are harmless.
    pub fn cancel(&mut self, params: &Value) {
        let Some(id) = params
            .get("id")
            .and_then(|id| serde_json::from_value(id.clone()).ok())
        else {
            return;
        };
        if let Some(cancel) = self.pending.remove(&id) {
            cancel.send(()).unwrap_or_default();
        }
    }

    /// Stop every session before the sidecars go down.
    pub fn shutdown(&self, runtime: &tokio::runtime::Runtime) {
        if let Some(service) = &self.service {
            runtime.block_on(service.shutdown());
        }
    }
}

/// The shared profiler with the .NET runtime, keeping artifacts under `output_dir`.
fn build_service(
    output_dir: PathBuf,
    sender: crossbeam_channel::Sender<Message>,
    runtime: &tokio::runtime::Runtime,
) -> ProfilerService {
    // Heap graphs are engine working data, kept out of the workspace (#664).
    let dotnet = DotNetRuntime::new(DotNetConfig {
        engine: None,
        output_dir: super::artifacts::heap_graph_directory(),
    });
    let config = ProfilerConfig {
        output_dir,
        ..ProfilerConfig::default()
    };
    let service = runtime.block_on(async move {
        ProfilerService::new(vec![Arc::new(dotnet)], config, Arc::new(Events { sender }))
    });
    info!(
        "profiler mounted: {} commands",
        commands::command_names(COMMAND_PREFIX).len()
    );
    service
}

/// The `experimental.lspProfiler` capability block: every runtime this host mounts.
/// Built from the runtime descriptions alone, so it is available before the
/// service exists (capabilities are answered before the tokio runtime starts).
pub fn capability_block() -> Value {
    use lsp_profiler::runtime::Runtime;
    let dotnet = DotNetRuntime::new(DotNetConfig::default());
    serde_json::json!({ "runtimes": [dotnet.info()] })
}

/// The protocol method and its parameters when `params` is a profiler command.
fn profiler_call(params: &Value) -> Option<(&'static str, Value)> {
    let command = params.get("command")?.as_str()?;
    let method = commands::method_for(COMMAND_PREFIX, command)?;
    let arguments = params
        .get("arguments")
        .and_then(Value::as_array)
        .and_then(|args| args.first().cloned())
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    Some((method, arguments))
}

/// Why a profiler command's arguments are not exactly one params object
/// ([PROF-WIRE-METHODS]); `None` when they are, or when the list is absent.
fn malformed_arguments(params: &Value) -> Option<&'static str> {
    match params.get("arguments") {
        None | Some(Value::Null) => None,
        Some(Value::Array(list)) => match list.as_slice() {
            [Value::Object(_)] => None,
            [_] => Some("the profiler params argument must be a JSON object"),
            _ => Some("a profiler command takes exactly one argument, its params object"),
        },
        Some(_) => Some("a profiler command's arguments must be a list of one params object"),
    }
}

/// Answer a profiler command whose arguments are malformed with `INVALID_PARAMS`.
fn refuse(
    id: RequestId,
    method: &'static str,
    reason: &'static str,
    sender: &crossbeam_channel::Sender<Message>,
) {
    warn!(method, reason, "profiler request refused");
    let error = ProfilerError::InvalidParams(reason.to_owned());
    let code = i32::try_from(error.code()).unwrap_or(-32000);
    if sender
        .send(Message::Response(Response::new_err(
            id,
            code,
            error.to_string(),
        )))
        .is_err()
    {
        warn!(method, "profiler response dropped: connection closed");
    }
}

/// Run one profiler method. The response carries a report's diagnostics to the
/// editor, so the service's own copy, kept for hosts that pull them, is evicted:
/// one per finished session would otherwise stay for the server's lifetime.
/// [PROFILER-SHARED-LIBRARY-HOST]
pub(super) async fn answer(
    service: &ProfilerService,
    method: &str,
    params: Value,
) -> Result<Value, ProfilerError> {
    let result = service.handle(method, params).await;
    service.clear_all_diagnostics().await;
    result
}

/// Emit exactly one response after completion or cancellation.
async fn complete(
    service: Arc<ProfilerService>,
    id: RequestId,
    method: &'static str,
    params: Value,
    mut cancelled: oneshot::Receiver<()>,
    sender: crossbeam_channel::Sender<Message>,
) {
    let started = std::time::Instant::now();
    let response = tokio::select! {
        biased;
        _ = &mut cancelled => Response::new_err(id, REQUEST_CANCELLED, "profiler operation cancelled".to_owned()),
        result = answer(&service, method, params) => match result {
            Ok(value) => Response::new_ok(id, value),
            Err(error) => {
                let code = i32::try_from(error.code()).unwrap_or(-32000);
                Response::new_err(id, code, error.to_string())
            }
        },
    };
    debug!(
        method,
        ms = started.elapsed().as_millis(),
        "profiler request finished"
    );
    if sender.send(Message::Response(response)).is_err() {
        warn!(method, "profiler response dropped: connection closed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiler_commands_are_recognised_with_their_first_argument() {
        let params = serde_json::json!({ "command": "sharplsp.lspProfiler.cpu.start", "arguments": [{ "pid": 7 }] });
        let (method, args) = profiler_call(&params).unwrap_or(("", Value::Null));
        assert_eq!(method, "lspProfiler/cpu/start");
        assert_eq!(args.get("pid"), Some(&Value::from(7)));
    }

    #[test]
    fn other_commands_are_left_to_the_server() {
        assert!(profiler_call(&serde_json::json!({ "command": "sharplsp.build" })).is_none());
        assert!(
            profiler_call(&serde_json::json!({ "command": "basilisk.lspProfiler.cpu.start" }))
                .is_none()
        );
    }

    #[test]
    fn anything_but_one_params_object_is_malformed() {
        let refused = [
            serde_json::json!([]),
            serde_json::json!([{}, {}]),
            serde_json::json!([42]),
            serde_json::json!(["pid=1"]),
            serde_json::json!([null]),
            serde_json::json!("pid=1"),
        ];
        for arguments in refused {
            let params = serde_json::json!({ "command": "sharplsp.lspProfiler.capabilities", "arguments": arguments });
            assert!(
                malformed_arguments(&params).is_some(),
                "{arguments} is not one params object"
            );
        }
    }

    #[test]
    fn one_params_object_or_no_argument_list_is_well_formed() {
        let accepted = [
            serde_json::json!({ "command": "sharplsp.lspProfiler.cpu.list" }),
            serde_json::json!({ "command": "sharplsp.lspProfiler.cpu.list", "arguments": null }),
            serde_json::json!({ "command": "sharplsp.lspProfiler.cpu.list", "arguments": [{}] }),
            serde_json::json!({ "command": "sharplsp.lspProfiler.cpu.start", "arguments": [{ "pid": 7 }] }),
        ];
        for params in accepted {
            assert_eq!(malformed_arguments(&params), None, "{params}");
        }
    }

    #[test]
    fn a_missing_argument_list_becomes_empty_params() {
        let params = serde_json::json!({ "command": "sharplsp.lspProfiler.capabilities" });
        let (_, args) = profiler_call(&params).unwrap_or(("", Value::Null));
        assert!(args.as_object().is_some_and(serde_json::Map::is_empty));
    }
}
