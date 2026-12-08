//! One worker thread answers every `sharplsp/workspaceSymbols`, never the
//! request loop: the walk parses every project and may wait on a compiler, and
//! the editor must keep getting answers meanwhile. Requests that queue while one
//! is answered are coalesced: one walk per solution answers all of them, so a
//! burst of refreshes behind a slow compiler costs one walk, not a pile of
//! threads. The thread ends when the host drops the worker.
//! Implements [PERF-PROGRESSIVE-LOAD].

use std::collections::HashMap;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Message, Request, RequestId, Response};
use tokio::runtime::Handle;
use tracing::{debug, warn};

use super::WorkspaceSymbolsParams;
use crate::sidecar::manager::SidecarManager;
use crate::vfs::Vfs;

/// The request this worker answers.
pub(crate) const METHOD: &str = "sharplsp/workspaceSymbols";

/// What every walk reads.
struct Context {
    /// The document store, for unsaved buffers.
    vfs: Arc<Vfs>,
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
        vfs: &Arc<Vfs>,
        runtime: &Handle,
        engines: [Option<&Arc<SidecarManager>>; 2],
        client: &Sender<Message>,
    ) -> Self {
        let (jobs, queue) = crossbeam_channel::unbounded();
        let context = Context {
            vfs: Arc::clone(vfs),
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
        if req.method != METHOD {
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

/// One walk per distinct solution in `batch`, its answer sent to every request for it.
fn answer(batch: Vec<Request>, context: &Context) {
    let mut by_solution: HashMap<Option<String>, Vec<RequestId>> = HashMap::new();
    for request in batch {
        let solution = serde_json::from_value::<WorkspaceSymbolsParams>(request.params)
            .ok()
            .map(|params| params.solution);
        by_solution.entry(solution).or_default().push(request.id);
    }
    if by_solution.values().any(|ids| ids.len() > 1) {
        debug!(solutions = by_solution.len(), "Coalesced explorer requests");
    }
    for (solution, ids) in by_solution {
        let result = walk(solution, context);
        for id in ids {
            send(id, &result, &context.client);
        }
    }
}

/// The explorer's answer for `solution`; a request without one is refused.
fn walk(solution: Option<String>, context: &Context) -> Result<serde_json::Value, String> {
    let solution = solution.ok_or("sharplsp/workspaceSymbols requires { solution: string }")?;
    let [csharp, fsharp] = context.engines.each_ref().map(Option::as_deref);
    super::handle(
        &WorkspaceSymbolsParams { solution },
        &context.vfs,
        &context.runtime,
        csharp.or(fsharp),
        fsharp,
    )
    .and_then(|response| Ok(serde_json::to_value(response)?))
    .map_err(|error| format!("{error:#}"))
}

/// Answer request `id` with `result`.
fn send(id: RequestId, result: &Result<serde_json::Value, String>, client: &Sender<Message>) {
    let response = match result {
        Ok(value) => Response::new_ok(id, value.clone()),
        Err(error) => {
            warn!(method = METHOD, %error, "Request failed");
            Response::new_err(
                id,
                crate::error_code_i32(lsp_server::ErrorCode::InternalError),
                error.clone(),
            )
        }
    };
    if client.send(Message::Response(response)).is_err() {
        warn!(
            method = METHOD,
            "Answer not delivered: the client connection is closed"
        );
    }
}
