//! `NuGet` requests answer from their own task: they wait on nuget.org, the
//! `dotnet` CLI, a project's restore lane or an `MSBuild` edit, and the input
//! loop must keep reading meanwhile (#237). [SHARPLSP-ARCHITECTURE-ROUTING]

use std::sync::Arc;

use anyhow::Result;
use crossbeam_channel::Sender;
use lsp_server::{Message, Request};
use serde_json::Value;
use tokio::runtime::Handle;
use tracing::warn;

use super::{handlers, update};
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;

/// The requests answered here.
const METHODS: [&str; 8] = [
    "sharplsp/nuget/search",
    "sharplsp/nuget/versions",
    "sharplsp/nuget/installed",
    "sharplsp/nuget/updatePreview",
    "sharplsp/nuget/install",
    "sharplsp/nuget/uninstall",
    "sharplsp/nuget/unused",
    "sharplsp/nuget/consolidate",
];

/// Take a `NuGet` request off the input loop and answer it when its work is
/// done; any other request is handed back. `engines` is C#, then F#.
pub(crate) fn take(
    host: &Host,
    req: Request,
    runtime: &Handle,
    sender: &Sender<Message>,
    engines: [Option<&Arc<SidecarManager>>; 2],
) -> Option<Request> {
    if !METHODS.contains(&req.method.as_str()) {
        return Some(req);
    }
    let (host, sender, handle) = (host.clone(), sender.clone(), runtime.clone());
    let engines = engines.map(Option::<&Arc<SidecarManager>>::cloned);
    drop(runtime.spawn_blocking(move || {
        let (id, method, started) = (
            req.id.clone(),
            req.method.clone(),
            std::time::Instant::now(),
        );
        let engines = engines.each_ref().map(Option::as_ref);
        let result = crate::telemetry::request_span(&host, &method)
            .in_scope(|| route(&host, req, &handle, &sender, engines));
        crate::telemetry::record_request(&host, &method, started.elapsed(), result.is_ok());
        let response = crate::dispatch::request_response(id, &method, result);
        if let Err(error) = sender.send(Message::Response(response)) {
            warn!(%error, method, "NuGet answer not delivered");
        }
    }));
    None
}

/// Hand `req` to its handler.
fn route(
    host: &Host,
    req: Request,
    runtime: &Handle,
    sender: &Sender<Message>,
    engines: [Option<&Arc<SidecarManager>>; 2],
) -> Result<Value> {
    let [csharp, fsharp] = engines;
    match req.method.as_str() {
        "sharplsp/nuget/search" => handlers::handle_search(host, req, runtime),
        "sharplsp/nuget/versions" => handlers::handle_versions(host, req, runtime),
        "sharplsp/nuget/installed" => handlers::handle_installed(host, req, runtime),
        "sharplsp/nuget/updatePreview" => update::handle_preview(host, req, runtime),
        "sharplsp/nuget/install" => {
            handlers::handle_install(host, req, runtime, sender.clone(), engines)
        }
        "sharplsp/nuget/uninstall" => {
            handlers::handle_uninstall(host, req, runtime, sender.clone(), engines)
        }
        "sharplsp/nuget/unused" => handlers::handle_unused(req, runtime, csharp, fsharp),
        _ => handlers::handle_consolidate(host, req, runtime, sender.clone(), engines),
    }
}

#[cfg(test)]
#[path = "off_loop_tests.rs"]
mod tests;
