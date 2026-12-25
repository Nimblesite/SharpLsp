//! Hover and navigation requests run off the input loop, so an edit or a
//! `$/cancelRequest` reaches the host while the compiler still works on one.
//! A request whose document changed is superseded: its compiler exchange ends
//! and the client is told the content was modified. Implements
//! [SHARPLSP-ARCHITECTURE-ROUTING], [DEFINITION-CACHE], [REFERENCES-SALSA]
//! and [HOVER-CACHING].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use lsp_server::{Message, Request};
use lsp_types::ProgressToken;
use lsp_types::request::{GotoImplementation, References, Request as _};
use lspkit_server::{CancellationToken, HandlerResult, JsonRpcError};
use serde_json::Value;

use super::Route;
use crate::sidecar::manager::SidecarManager;
use crate::signal::Signal;
use crate::tree_sitter_parse::LangId;
use crate::{hierarchy, host_state::Host};

pub(crate) mod document;
pub(crate) mod editor;

/// The requests answered here: each names one position of one document.
pub const METHODS: [&str; 7] = [
    "textDocument/hover",
    "textDocument/definition",
    "textDocument/typeDefinition",
    "textDocument/declaration",
    "textDocument/implementation",
    "textDocument/references",
    "textDocument/documentHighlight",
];

/// The most locations one partial result carries. [REFERENCES-PERFORMANCE]
const PARTIAL_CHUNK: usize = 200;

/// Sends one partial result of the request being answered; fails once the
/// request was cancelled or superseded.
pub type Partial<'a> = &'a dyn Fn(&ProgressToken, &Value) -> Result<()>;

/// LSP `ContentModified`: the document changed under the request.
const CONTENT_MODIFIED: i32 = -32801;
/// What the shared dispatcher answers a superseded request with.
const SUPERSEDED: i32 = -32802;

/// How long a request superseded by something other than its own document's
/// change keeps being asked again before it answers `ContentModified`. A reload
/// re-arms the file watcher, and a watcher under load reports lost events many
/// times a second; each report ends the attempt in flight at once, so the bound
/// is time, never a number of attempts.
pub const RETRY_BUDGET: Duration = Duration::from_secs(30);

/// The pause before a request is asked again, which lets a reload begin
/// without keeping the answer from a quiet moment between two reports.
pub const RETRY_PAUSE: Duration = Duration::from_millis(25);

/// What the host knows of the requests in flight. [SHARPLSP-ARCHITECTURE-STATE]
pub(crate) struct Requests {
    /// The debounce window in milliseconds (`server.debounce_ms`).
    pub(crate) debounce_ms: Signal<u64>,
    /// When a document last changed.
    last_edit: Signal<Option<Instant>>,
    /// Requests and document changes, as the protocol reader saw them.
    order: Signal<Order>,
}

impl Default for Requests {
    fn default() -> Self {
        Self {
            debounce_ms: Signal::new(150),
            last_edit: Signal::default(),
            order: Signal::default(),
        }
    }
}

/// The protocol reader's order of requests and document changes.
#[derive(Default)]
struct Order {
    /// The last position handed out.
    sequence: u64,
    /// Each document's last open, change or close, by its path key.
    changed: HashMap<String, u64>,
    /// Each request in flight: when it arrived and the document it asks about.
    arrived: HashMap<String, (u64, String)>,
}

impl Order {
    /// The next position.
    const fn next(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }
}

/// The protocol reader saw `request`, which asks about the document `key`.
pub fn arrived(host: &Host, request: &Request, key: &str) {
    drop(host.requests.order.update(|order| {
        let entry = (order.next(), key.to_owned());
        order.arrived.insert(request.id.to_string(), entry)
    }));
}

/// The protocol reader saw the document `key` open, change or close.
pub fn document_changed(host: &Host, key: &str) {
    let _previous = host.requests.order.update(|order| {
        let position = order.next();
        order.changed.insert(key.to_owned(), position)
    });
}

/// `request` was answered; it is no longer in flight.
pub fn finished(host: &Host, request: &Request) {
    let id = request.id.to_string();
    drop(
        host.requests
            .order
            .update(|order| order.arrived.remove(&id)),
    );
}

/// Whether a superseded request is asked again: its document has not changed
/// since the request arrived, so what superseded it was a lost watcher event
/// or a reload, which every request shares, never an edit of its own. No edit
/// ends a [`document`] query, so whatever superseded one was such an event.
pub fn asks_again(host: &Host, request: &Request, result: &HandlerResult) -> bool {
    let superseded = matches!(result, HandlerResult::Err(error) if error.code == SUPERSEDED);
    if !superseded || !user_request(&request.method) {
        return false;
    }
    if document::owns(&request.method) {
        return true;
    }
    host.requests.order.read(|order| {
        let arrival = order.arrived.get(&request.id.to_string());
        arrival.is_some_and(|(arrival, key)| {
            order
                .changed
                .get(key)
                .is_none_or(|changed| changed < arrival)
        })
    })
}

/// Whether a failure of `method` reaches the user, never a retriggered pull.
pub fn user_request(method: &str) -> bool {
    let rename = method == "textDocument/rename";
    handles(method) || hierarchy::METHODS.contains(&method) || rename || document::owns(method)
}

/// Whether `method` is answered here.
pub fn handles(method: &str) -> bool {
    METHODS.contains(&method)
}

/// Whether the shared dispatcher owns this compiler-backed editor request.
pub(crate) fn handles_background(method: &str) -> bool {
    handles(method) || editor::methods().any(|owned| owned == method) || document::owns(method)
}

/// A document changed: requests arriving inside the debounce window wait it
/// out before they reach a compiler.
pub fn edited(host: &Host) {
    let _previous = host.requests.last_edit.set(Some(Instant::now()));
}

/// What is left of the debounce window since the last edit.
fn remaining(host: &Host) -> Duration {
    let window = Duration::from_millis(host.requests.debounce_ms.get());
    host.requests
        .last_edit
        .get()
        .map_or(Duration::ZERO, |at| window.saturating_sub(at.elapsed()))
}

/// Wait out the debounce window, and say whether the request is still wanted.
/// While the user types, each keystroke supersedes the requests of the one
/// before, and they end here without a compiler round trip.
fn still_wanted(host: &Host, route: &Route) -> bool {
    let wait = remaining(host);
    if !wait.is_zero() {
        route.runtime.block_on(async {
            tokio::select! {
                () = route.cancel.cancelled() => {}
                () = tokio::time::sleep(wait) => {}
            }
        });
    }
    !route.cancel.is_cancelled()
}

/// Answer one of [`METHODS`] through the sidecar that owns its document.
/// `engines` is the F# sidecar, then the C# one.
pub fn answer(
    host: &Host,
    request: Request,
    engines: [Option<&Arc<SidecarManager>>; 2],
    runtime: &tokio::runtime::Handle,
    cancel: &CancellationToken,
    sender: &crossbeam_channel::Sender<Message>,
    partial: Partial<'_>,
) -> Result<Value> {
    let [fsharp, csharp] = engines;
    let token = partial_token(&request);
    let (primary, fallback) =
        crate::dispatch::pick_sidecar_with_fallback(host, &request, csharp, fsharp);
    let route = Route {
        runtime: runtime.clone(),
        cancel: cancel.clone(),
        primary: primary.cloned(),
        fallback: fallback.cloned(),
    };
    let editor_query = !handles(&request.method);
    if route.cancel.is_cancelled() || (!editor_query && !still_wanted(host, &route)) {
        return Ok(Value::Null);
    }
    // Background work yields to this request now: its first exchange may be
    // the buffer hand-over below, which preempts nothing by itself.
    for engine in engines.into_iter().flatten() {
        engine.yield_to(&request.method);
    }
    let uri = crate::dispatch::request_document_uri(&request.params);
    let value = if editor_query {
        editor::answer(
            host,
            request,
            route.caller(),
            [route.primary.as_ref(), csharp, fsharp],
        )?
    } else {
        navigation(host, request, route, fsharp, uri.as_ref())?
    };
    // Before the answer is sent: a semantic answer computed from an upgraded
    // tier-1 compilation must never reach the editor while the published
    // diagnostics still show the tier-2 placeholder.
    // [SCRIPT-FILEBASED-REFERENCES-FALLBACK], [DIAG-PUSH-GATE]
    crate::diagnostic_publish::converge_provisional_publication(
        host,
        uri.as_ref(),
        runtime,
        csharp,
        fsharp,
        sender,
    );
    streamed(token.as_ref(), value, partial)
}

/// Navigation through F# can resolve unsaved declarations from C# buffers.
fn navigation(
    host: &Host,
    request: Request,
    route: Route,
    fsharp: Option<&Arc<SidecarManager>>,
    uri: Option<&lsp_types::Uri>,
) -> Result<Value> {
    if uri.and_then(|uri| LangId::from_uri(uri, &host.templates)) == Some(LangId::FSharp)
        && request.method != GotoImplementation::METHOD
    {
        crate::cross_language::share_csharp_buffers(route.caller(), fsharp);
    }
    super::handle(host, request, route)
}

/// The token a `textDocument/references` request asks partial results under.
fn partial_token(request: &Request) -> Option<ProgressToken> {
    let token = request.params.get("partialResultToken")?.clone();
    (request.method == References::METHOD)
        .then(|| serde_json::from_value(token).ok())
        .flatten()
}

/// `value`, or an empty result once a large answer went out as partial results
/// of at most [`PARTIAL_CHUNK`] locations each, in order. [REFERENCES-PERFORMANCE]
fn streamed(token: Option<&ProgressToken>, value: Value, partial: Partial<'_>) -> Result<Value> {
    match (token, value) {
        (Some(token), Value::Array(locations)) if locations.len() > PARTIAL_CHUNK => {
            locations
                .chunks(PARTIAL_CHUNK)
                .try_for_each(|chunk| partial(token, &Value::Array(chunk.to_vec())))?;
            Ok(Value::Array(Vec::new()))
        }
        (_, value) => Ok(value),
    }
}

/// A superseded editor request answers `ContentModified`, which
/// every client drops silently; only diagnostics and code lenses retrigger.
pub fn superseded(method: &str, result: HandlerResult) -> HandlerResult {
    match result {
        HandlerResult::Err(error) if handles_background(method) && error.code == SUPERSEDED => {
            HandlerResult::Err(JsonRpcError::new(CONTENT_MODIFIED, "Content modified"))
        }
        other => other,
    }
}

#[cfg(test)]
mod tests;
