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
/// change keeps being asked again before it answers `ContentModified`. A reload re-arms the file watcher, and a watcher under load reports
/// lost events many times a second; each report ends the attempt in flight at
/// once, so the bound is time, never a number of attempts.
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
/// or a reload, which every request shares, never an edit of its own.
pub fn asks_again(host: &Host, request: &Request, result: &HandlerResult) -> bool {
    let superseded = matches!(result, HandlerResult::Err(error) if error.code == SUPERSEDED);
    if !superseded || !user_request(&request.method) {
        return false;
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
    // Before the answer is sent: see `dispatch::handle_request`. [DIAG-PUSH-GATE]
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
mod tests {
    use super::*;

    #[test]
    fn only_superseded_semantic_requests_answer_content_modified() {
        let superseded_error = || HandlerResult::Err(JsonRpcError::new(SUPERSEDED, "superseded"));
        let code = |result: HandlerResult| match result {
            HandlerResult::Err(error) => Some(error.code),
            _ => None,
        };
        for method in METHODS.into_iter().chain(editor::methods()) {
            assert!(handles_background(method));
            assert_eq!(
                code(superseded(method, superseded_error())),
                Some(CONTENT_MODIFIED),
                "{method} drops silently"
            );
            let cancelled = HandlerResult::Err(JsonRpcError::new(-32800, "cancelled"));
            assert_eq!(code(superseded(method, cancelled)), Some(-32800));
        }
        for method in ["textDocument/codeLens", "textDocument/diagnostic"] {
            assert!(!handles(method));
            let kept = superseded(method, superseded_error());
            assert_eq!(code(kept), Some(SUPERSEDED), "{method} still retriggers");
        }
        let answered = superseded("textDocument/hover", HandlerResult::Ok(Value::Null));
        assert!(matches!(answered, HandlerResult::Ok(Value::Null)));
    }

    #[test]
    fn a_request_superseded_by_anything_but_its_own_edit_is_asked_again() {
        let request = |id: i32, method: &str| Request {
            id: id.into(),
            method: method.to_owned(),
            params: Value::Null,
        };
        let host = Host::default();
        let superseded_error = || HandlerResult::Err(JsonRpcError::new(SUPERSEDED, "superseded"));
        let (hover, key) = (request(880_001, "textDocument/hover"), "/retry/program.cs");
        assert!(
            !asks_again(&host, &hover, &superseded_error()),
            "unknown until it arrives"
        );
        arrived(&host, &hover, key);
        assert!(
            asks_again(&host, &hover, &superseded_error()),
            "a reload superseded it"
        );
        let cancelled = HandlerResult::Err(JsonRpcError::new(-32800, "cancelled"));
        assert!(!asks_again(&host, &hover, &cancelled), "a cancel is final");
        assert!(!asks_again(&host, &hover, &HandlerResult::Ok(Value::Null)));
        let lens = request(880_002, "textDocument/codeLens");
        arrived(&host, &lens, key);
        assert!(
            !asks_again(&host, &lens, &superseded_error()),
            "a lens retriggers"
        );

        // Another document's change is not its own; its own ends it.
        document_changed(&host, "/retry/other.cs");
        assert!(asks_again(&host, &hover, &superseded_error()));
        document_changed(&host, key);
        assert!(
            !asks_again(&host, &hover, &superseded_error()),
            "its own edit ends it"
        );
        // A request that arrives after the edit is not ended by it.
        let later = request(880_003, "textDocument/definition");
        arrived(&host, &later, key);
        assert!(asks_again(&host, &later, &superseded_error()));
        finished(&host, &later);
        assert!(
            !asks_again(&host, &later, &superseded_error()),
            "answered requests are forgotten"
        );
        finished(&host, &hover);
        finished(&host, &lens);
    }

    /// A rename a reload superseded is the user's gesture, not a retrigger:
    /// it is asked again, and its own edit still ends it.
    #[test]
    fn a_rename_superseded_by_a_reload_is_asked_again() {
        let rename = Request {
            id: 880_004.into(),
            method: "textDocument/rename".to_owned(),
            params: Value::Null,
        };
        let host = Host::default();
        let superseded_error = || HandlerResult::Err(JsonRpcError::new(SUPERSEDED, "superseded"));
        let key = "/retry/rename.fs";
        arrived(&host, &rename, key);
        assert!(
            asks_again(&host, &rename, &superseded_error()),
            "a reload superseded it"
        );
        let code = match superseded(&rename.method, superseded_error()) {
            HandlerResult::Err(error) => Some(error.code),
            _ => None,
        };
        assert_eq!(
            code,
            Some(SUPERSEDED),
            "out of budget it stays retryable, never dropped as content modified"
        );
        document_changed(&host, key);
        assert!(
            !asks_again(&host, &rename, &superseded_error()),
            "its own edit ends it"
        );
        finished(&host, &rename);
    }

    #[test]
    fn a_large_answer_streams_in_order_and_small_ones_do_not() {
        use std::cell::RefCell;
        let token = ProgressToken::String("refs".to_owned());
        let sent: RefCell<Vec<(ProgressToken, Value)>> = RefCell::new(Vec::new());
        let partial = |token: &ProgressToken, value: &Value| {
            sent.borrow_mut().push((token.clone(), value.clone()));
            Ok(())
        };
        let answer = |count: u32| Value::Array((0..count).map(Value::from).collect());

        let large = streamed(Some(&token), answer(450), &partial).ok();
        assert_eq!(large, Some(serde_json::json!([])), "the response is empty");
        let sizes: Vec<usize> = sent
            .borrow()
            .iter()
            .map(|(_, chunk)| chunk.as_array().map_or(0, Vec::len))
            .collect();
        assert_eq!(sizes, [200, 200, 50]);
        assert!(
            sent.borrow()
                .iter()
                .all(|(sent_under, _)| *sent_under == token)
        );
        let all: Vec<Value> = sent
            .borrow()
            .iter()
            .flat_map(|(_, chunk)| chunk.as_array().cloned().unwrap_or_default())
            .collect();
        assert_eq!(Value::Array(all), answer(450), "every location, in order");

        sent.borrow_mut().clear();
        assert_eq!(
            streamed(Some(&token), answer(200), &partial).ok(),
            Some(answer(200))
        );
        assert_eq!(
            streamed(None, answer(450), &partial).ok(),
            Some(answer(450))
        );
        assert_eq!(
            streamed(Some(&token), Value::Null, &partial).ok(),
            Some(Value::Null)
        );
        assert!(sent.borrow().is_empty(), "nothing else is streamed");

        let ended = |_: &ProgressToken, _: &Value| anyhow::bail!("request cancelled");
        assert!(streamed(Some(&token), answer(450), &ended).is_err());
    }

    #[test]
    fn only_references_ask_for_partial_results() {
        let request = |method: &str, params: Value| Request {
            id: 1.into(),
            method: method.to_owned(),
            params,
        };
        let with_token = serde_json::json!({"partialResultToken": "refs"});
        assert_eq!(
            partial_token(&request("textDocument/references", with_token.clone())),
            Some(ProgressToken::String("refs".to_owned()))
        );
        let numbered = serde_json::json!({"partialResultToken": 7});
        assert_eq!(
            partial_token(&request("textDocument/references", numbered)),
            Some(ProgressToken::Number(7))
        );
        assert_eq!(
            partial_token(&request("textDocument/definition", with_token)),
            None
        );
        let without = serde_json::json!({"textDocument": {"uri": "file:///a.cs"}});
        assert_eq!(
            partial_token(&request("textDocument/references", without)),
            None
        );
    }

    #[test]
    fn the_debounce_window_runs_from_the_last_edit() {
        let host = Host::default();
        let configure = |window| host.requests.debounce_ms.set(window);
        assert_eq!(configure(0), 150, "the default window");
        edited(&host);
        assert_eq!(
            remaining(&host),
            Duration::ZERO,
            "a zero window never waits"
        );
        assert_eq!(configure(60_000), 0);
        edited(&host);
        let left = remaining(&host);
        assert!(left > Duration::from_secs(59) && left <= Duration::from_secs(60));
        assert_eq!(configure(150), 60_000);
        std::thread::sleep(Duration::from_millis(160));
        assert_eq!(remaining(&host), Duration::ZERO, "the window has passed");
    }
}
