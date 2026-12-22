//! Mounts the shared profiler in the `SharpLsp` host. Implements
//! [PROFILER-SHARED-LIBRARY-HOST].
//!
//! The library owns every profiling decision; this module only routes
//! `workspace/executeCommand` requests under the `sharplsp.lspProfiler.*`
//! prefix to [`ProfilerService`], answers with the protocol's JSON-RPC error
//! codes, forwards the service's notifications to the client, and honours
//! `$/cancelRequest` while an operation is in flight.

use std::path::PathBuf;
use std::sync::Arc;

use crate::command_host::{self, Call, CommandError, InFlight};
use crate::profiler::dotnet::{DotNetConfig, DotNetRuntime};
use async_trait::async_trait;
use lsp_profiler::commands;
use lsp_profiler::{ProfilerConfig, ProfilerError, ProfilerEvents, ProfilerService};
use lsp_server::{Message, Notification, Request};
use serde_json::Value;
use tracing::{info, warn};

/// The host prefix of every profiler command: `sharplsp.lspProfiler.<area>.<action>`.
pub const COMMAND_PREFIX: &str = "sharplsp";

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
    /// In-flight requests, cancellable by `$/cancelRequest`.
    in_flight: InFlight,
}

impl ProfilerHost {
    /// A profiler whose artifacts go under `config.output_directory` resolved
    /// against `root`; nothing is built or written until its first command.
    pub fn mount(root: &std::path::Path, config: &crate::config::ProfilerConfig) -> Self {
        Self {
            root: root.to_path_buf(),
            output_directory: config.output_directory.clone(),
            service: None,
            in_flight: InFlight::default(),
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
        let Some((method, arguments)) = profiler_call(&req.params) else {
            return false;
        };
        let refuse = |reason: &str| error(&ProfilerError::InvalidParams(reason.to_owned()));
        let Some(params) =
            command_host::accept(Call::new(&req.id, method, arguments), refuse, sender)
        else {
            return true;
        };
        let service = self.service(runtime, sender);
        let work = async move {
            answer(&service, method, params)
                .await
                .map_err(|e| error(&e))
        };
        self.in_flight.spawn(&req.id, method, work, runtime, sender);
        true
    }

    /// Consume a `$/cancelRequest`; unknown and completed IDs are harmless.
    pub fn cancel(&mut self, params: &Value) {
        self.in_flight.cancel(params);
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

/// The protocol method and its one params object (or why the arguments are not
/// one) when `params` is a profiler command ([PROF-WIRE-METHODS]).
fn profiler_call(params: &Value) -> Option<(&'static str, Result<Value, &'static str>)> {
    let (command, arguments) = command_host::command_call(params)?;
    Some((commands::method_for(COMMAND_PREFIX, command)?, arguments))
}

/// A profiler error as the command's JSON-RPC error.
fn error(error: &ProfilerError) -> CommandError {
    command_host::command_error(error.code(), error.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiler_commands_are_recognised_with_their_first_argument() {
        let params = serde_json::json!({ "command": "sharplsp.lspProfiler.cpu.start", "arguments": [{ "pid": 7 }] });
        let (method, args) = profiler_call(&params).unwrap_or(("", Ok(Value::Null)));
        assert_eq!(method, "lspProfiler/cpu/start");
        assert_eq!(
            args.ok().and_then(|a| a.get("pid").cloned()),
            Some(Value::from(7))
        );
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
    fn a_missing_argument_list_becomes_empty_params() {
        let params = serde_json::json!({ "command": "sharplsp.lspProfiler.capabilities" });
        let (_, args) = profiler_call(&params).unwrap_or(("", Ok(Value::Null)));
        assert!(args.is_ok_and(|a| a.as_object().is_some_and(serde_json::Map::is_empty)));
    }
}
