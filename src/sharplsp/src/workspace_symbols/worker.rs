//! One worker thread answers every `sharplsp/workspaceSymbols` and
//! `sharplsp/projectSymbols`, never the
//! request loop: the walk parses every project and may wait on a compiler, and
//! the editor must keep getting answers meanwhile. Requests that queue while one
//! is answered are coalesced: one walk per solution answers all of them, so a
//! burst of refreshes behind a slow compiler costs one walk, not a pile of
//! threads. The thread ends when the host drops the worker.
//! Implements [PERF-PROGRESSIVE-LOAD].

use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, Request, RequestId, Response};
use tokio::runtime::Handle;
use tracing::{debug, warn};

use super::{ProjectSymbolsParams, WorkspaceSymbolsParams};
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;

/// The explorer's tree request.
pub(crate) const METHOD: &str = "sharplsp/workspaceSymbols";
/// One project's symbols, asked when the explorer shows them. [PERF-PROGRESSIVE-LOAD]
pub(crate) const PROJECT_METHOD: &str = "sharplsp/projectSymbols";

/// What one queued request asks; equal asks share one walk.
#[derive(PartialEq, Eq)]
enum Ask {
    /// The tree of a solution, lazy or with every symbol.
    Tree(WorkspaceSymbolsParams),
    /// One project's symbols.
    Project(ProjectSymbolsParams),
    /// Params that do not decode, refused with this reason.
    Malformed(&'static str),
}

impl Ask {
    /// What `request` asks.
    fn of(request: &Request) -> Self {
        let params = request.params.clone();
        if request.method == PROJECT_METHOD {
            return serde_json::from_value(params).map_or(
                Self::Malformed("sharplsp/projectSymbols requires { solution, project }"),
                Self::Project,
            );
        }
        serde_json::from_value(params).map_or(
            Self::Malformed("sharplsp/workspaceSymbols requires { solution: string }"),
            Self::Tree,
        )
    }
}

/// What every walk reads.
struct Context {
    /// The root of the host state: unsaved buffers and cached answers.
    host: Host,
    /// The runtime compiler requests run on.
    runtime: Handle,
    /// The C# compiler, then the F# one.
    engines: [Option<Arc<SidecarManager>>; 2],
    /// Where answers go.
    client: Sender<Message>,
}

/// The handle the request loop queues requests on.
pub(crate) struct Worker {
    /// The queue; dropping it ends the thread.
    jobs: Sender<Request>,
}

impl Worker {
    /// Start the worker thread.
    pub(crate) fn start(
        host: &Host,
        runtime: &Handle,
        engines: [Option<&Arc<SidecarManager>>; 2],
        client: &Sender<Message>,
    ) -> Self {
        let (jobs, queue) = crossbeam_channel::unbounded();
        let context = Context {
            host: host.clone(),
            runtime: runtime.clone(),
            engines: engines.map(|engine| engine.map(Arc::clone)),
            client: client.clone(),
        };
        let started = std::thread::Builder::new()
            .name("workspace-symbols".to_owned())
            .spawn(move || run(&queue, &context));
        if let Err(error) = started {
            warn!(%error, "Solution Explorer worker not started");
        }
        Self { jobs }
    }

    /// Queue `req` when it is the explorer's request; whether it was taken.
    pub(crate) fn take(&self, req: &Request) -> bool {
        if req.method != METHOD && req.method != PROJECT_METHOD {
            return false;
        }
        if let Err(error) = self.jobs.send(req.clone()) {
            warn!(%error, "Solution Explorer worker gone; answering inline");
            return false;
        }
        true
    }
}

/// Answer queued requests until the host drops the worker.
fn run(queue: &Receiver<Request>, context: &Context) {
    while let Ok(first) = queue.recv() {
        let batch: Vec<Request> = std::iter::once(first).chain(queue.try_iter()).collect();
        answer(batch, context);
    }
    debug!("Solution Explorer worker stopped");
}

/// One walk per distinct ask in `batch`, its answer sent to every request for
/// it: [`sharplsp_load_state::coalesce`] answers each request exactly once, with
/// its own ask's walk (proved with Kani).
fn answer(batch: Vec<Request>, context: &Context) {
    let keyed = batch
        .into_iter()
        .map(|request| (Ask::of(&request), request.id));
    let groups = sharplsp_load_state::coalesce::coalesce(keyed);
    if groups.iter().any(|(_, ids)| ids.len() > 1) {
        debug!(asks = groups.len(), "Coalesced explorer requests");
    }
    for (ask, ids) in groups {
        send(&ids, walk(&ask, context), &context.client);
    }
}

/// The explorer's answer to `ask`.
fn walk(ask: &Ask, context: &Context) -> Result<serde_json::Value, String> {
    let host = &context.host;
    let [csharp, fsharp] = context.engines.each_ref().map(Option::as_deref);
    let (runtime, solution_sidecar) = (&context.runtime, csharp.or(fsharp));
    match ask {
        Ask::Tree(params) => super::handle(host, params, runtime, solution_sidecar, fsharp)
            .and_then(|tree| Ok(serde_json::to_value(tree)?)),
        Ask::Project(params) => super::project(host, params, runtime, solution_sidecar, fsharp)
            .and_then(|node| Ok(serde_json::to_value(node)?)),
        Ask::Malformed(reason) => return Err((*reason).to_owned()),
    }
    .map_err(|error| format!("{error:#}"))
}

/// Answer every request in `ids` with `result`; only all but the last answer
/// is a copy, so one large tree is never held more than twice.
fn send(ids: &[RequestId], result: Result<serde_json::Value, String>, client: &Sender<Message>) {
    let Some((last, rest)) = ids.split_last() else {
        return;
    };
    let respond = |id: RequestId, result: Result<serde_json::Value, String>| {
        let response = match result {
            Ok(value) => Response::new_ok(id, value),
            Err(error) => {
                warn!(method = METHOD, %error, "Request failed");
                let code = crate::error_code_i32(lsp_server::ErrorCode::InternalError);
                Response::new_err(id, code, error)
            }
        };
        if client.send(Message::Response(response)).is_err() {
            warn!(
                method = METHOD,
                "Answer not delivered: the client connection is closed"
            );
        }
    };
    for id in rest {
        respond(id.clone(), result.clone());
    }
    respond(last.clone(), result);
}
