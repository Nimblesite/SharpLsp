//! `NuGet`, project-file, framework-switch and hot reload requests, and the
//! resolve step of a choice the user made, answer from their own task: they wait
//! on nuget.org, the `dotnet` CLI, a project's restore lane, an `MSBuild` edit
//! or a compiler, and the input loop must keep reading meanwhile (#237). The
//! ones that change a project or the running program still run one at a time, in
//! arrival order. Nothing ends one that has begun, and none is asked twice.
//! [SHARPLSP-ARCHITECTURE-ROUTING]

use std::sync::Arc;

use anyhow::Result;
use crossbeam_channel::Sender;
use lsp_server::{Message, Request};
use lsp_types::request::{CodeActionResolveRequest, Request as _, ResolveCompletionItem};
use serde_json::Value;
use tokio::runtime::Handle;
use tracing::warn;

use super::pick_sidecar;
use crate::host_state::Host;
use crate::nuget::{handlers, update};
use crate::sidecar::manager::SidecarManager;
use crate::{code_actions, hot_reload, import_command, project_edit, semantic};

/// The `NuGet` requests answered here.
const METHODS: [&str; 9] = [
    "sharplsp/nuget/targets",
    "sharplsp/nuget/search",
    "sharplsp/nuget/versions",
    "sharplsp/nuget/installed",
    "sharplsp/nuget/updatePreview",
    "sharplsp/nuget/install",
    "sharplsp/nuget/uninstall",
    "sharplsp/nuget/unused",
    "sharplsp/nuget/consolidate",
];

/// The switch of a project's active target framework. [NETFX-CONTEXT]
const SWITCH: &str = "sharplsp/setTargetFramework";

/// The resolve step of an accepted completion or a chosen code action. A
/// compiler gives an action out once, and a completion item is a place in the
/// last list it offered, so a reload that ended this step, or asked it again,
/// would lose the user's quick fix or add another item's `using`.
/// [SHARPLSP-FEATURES-INTELLIGENCE-COMPLETION-OPEN] [REFACTOR-NEVER-SILENT]
const CHOICES: [&str; 2] = [
    ResolveCompletionItem::METHOD,
    CodeActionResolveRequest::METHOD,
];

/// Whether `req` is answered here: a `NuGet` request, a compile-item edit
/// (#493, [SE-ADD-FILE-REQUEST]), a framework switch, a hot reload step, a
/// resolve step or the reference behind an import quick fix
/// ([REFACTOR-IMPORT-REFERENCE]).
fn owns(req: &Request) -> bool {
    METHODS.contains(&req.method.as_str())
        || CHOICES.contains(&req.method.as_str())
        || [SWITCH, hot_reload::METHOD].contains(&req.method.as_str())
        || project_edit::edit_for(&req.method).is_some()
        || import_command::is_import_command(req)
}

/// The `NuGet` requests that write a project file. They, the compile-item
/// edits, an import's reference, a framework switch and a hot reload step change
/// what a compiler answers from, so they run one at a time, in the order they
/// arrived.
const WRITES: [&str; 3] = [
    "sharplsp/nuget/install",
    "sharplsp/nuget/uninstall",
    "sharplsp/nuget/consolidate",
];

/// Whether `req` changes what a compiler answers from.
fn writes(req: &Request) -> bool {
    let method = req.method.as_str();
    let reads = METHODS.contains(&method) || CHOICES.contains(&method);
    !reads || WRITES.contains(&method)
}

/// Take such a request off the input loop and answer it when its work is
/// done; any other request is handed back. `engines` is C#, then F#.
pub(crate) fn take(
    host: &Host,
    req: Request,
    runtime: &Handle,
    sender: &Sender<Message>,
    engines: [Option<&Arc<SidecarManager>>; 2],
) -> Option<Request> {
    if !owns(&req) {
        return Some(req);
    }
    let turn = writes(&req).then(|| crate::nuget::lanes::queue_write(host));
    let (host, sender, handle) = (host.clone(), sender.clone(), runtime.clone());
    let engines = engines.map(Option::<&Arc<SidecarManager>>::cloned);
    drop(runtime.spawn_blocking(move || {
        let (id, method, started) = (
            req.id.clone(),
            req.method.clone(),
            std::time::Instant::now(),
        );
        let engines = engines.each_ref().map(Option::as_ref);
        let _writing = turn.map(crate::nuget::lanes::WriteTurn::wait);
        let result = crate::telemetry::request_span(&host, &method)
            .in_scope(|| route(&host, req, &handle, &sender, engines));
        crate::telemetry::record_request(&host, &method, started.elapsed(), result.is_ok());
        let response = crate::dispatch::request_response(id, &method, result);
        if let Err(error) = sender.send(Message::Response(response)) {
            warn!(%error, method, "Answer not delivered");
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
        "workspace/executeCommand" => import_command::handle(&req, runtime, sender.clone(), csharp),
        SWITCH => switch(host, req, runtime, sender, engines),
        hot_reload::METHOD => hot_reload::handle(req, runtime, csharp),
        ResolveCompletionItem::METHOD => {
            let owner = pick_sidecar(host, &req, csharp, fsharp);
            semantic::completion::handle_completion_resolve(req, runtime.into(), owner)
        }
        CodeActionResolveRequest::METHOD => {
            let owner = pick_sidecar(host, &req, csharp, fsharp);
            code_actions::handle_code_action_resolve(host, req, runtime, owner)
        }
        method if project_edit::edit_for(method).is_some() => {
            project_edit::handle(host, req, runtime, csharp)
        }
        "sharplsp/nuget/targets" => handlers::handle_targets(req),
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

/// Switch the project's framework, drop what the switch made stale, publish
/// the open documents again, and only then tell the editor. [NETFX-CONTEXT]
fn switch(
    host: &Host,
    req: Request,
    runtime: &Handle,
    sender: &Sender<Message>,
    [csharp, fsharp]: [Option<&Arc<SidecarManager>>; 2],
) -> Result<Value> {
    let owner = pick_sidecar(host, &req, csharp, fsharp);
    let switched = crate::target_framework::handle_set(req, runtime, owner)?;
    host.memo.invalidate();
    crate::diagnostic_publish::republish_open_diagnostics(host, runtime, csharp, fsharp, sender);
    switched.announce(host, sender)
}

#[cfg(test)]
#[path = "off_loop_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "unrepeatable_tests.rs"]
mod unrepeatable_tests;
