//! Request routing: every `textDocument/*`, `workspace/*` and `sharplsp/*`
//! request is matched here and handed to its feature module, with the
//! sidecar chosen by the document's language. [SHARPLSP-ARCHITECTURE-ROUTING]

use std::sync::Arc;

use anyhow::Result;
use lsp_server::{Connection, Message, Request, Response};
use lsp_types::{
    Uri,
    request::{
        DocumentSymbolRequest, FoldingRangeRequest, HoverRequest, Request as _,
        SelectionRangeRequest, WorkspaceSymbolRequest,
    },
};
use tracing::{debug, error};

use crate::diagnostic_publish::{
    converge_provisional_publication, republish_open_diagnostics, sidecar_for_uri,
};
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::{LangId, Trees, TsParsers};
use crate::{
    code_actions, handlers, nuget, semantic, solution_load, target_framework,
    workspace_symbol_query,
};

mod custom;

use custom::handle_custom_request;

/// What every route reads besides the request itself.
#[derive(Clone, Copy)]
pub(crate) struct RequestContext<'a> {
    /// The root of the host state.
    pub(crate) host: &'a Host,
    /// The tree-sitter parsers.
    pub(crate) parsers: &'a TsParsers,
    /// The client connection responses go out on.
    pub(crate) connection: &'a Connection,
    /// The runtime sidecar calls run on.
    pub(crate) runtime: &'a tokio::runtime::Runtime,
    /// The C# sidecar, when C# is enabled.
    pub(crate) csharp: Option<&'a Arc<SidecarManager>>,
    /// The F# sidecar, when F# is enabled.
    pub(crate) fsharp: Option<&'a Arc<SidecarManager>>,
    /// The Solution Explorer's worker. [PERF-PROGRESSIVE-LOAD]
    pub(crate) explorer: &'a crate::workspace_symbols::Worker,
}

/// A route's answer, or the request handed back for the next route.
type Routed = std::result::Result<Result<serde_json::Value>, Request>;

/// Answer `req` inside its telemetry span, recording its duration and outcome.
pub(crate) fn answer(req: Request, ctx: RequestContext<'_>) -> Result<()> {
    let host = ctx.host;
    let (method, started) = (req.method.clone(), std::time::Instant::now());
    let answered =
        crate::telemetry::request_span(host, &method).in_scope(|| handle_request(req, ctx));
    crate::telemetry::record_request(host, &method, started.elapsed(), answered.is_ok());
    answered
}

/// Dispatch an incoming LSP request to the appropriate handler.
fn handle_request(req: Request, ctx: RequestContext<'_>) -> Result<()> {
    let host = ctx.host;
    let (runtime, sender) = (ctx.runtime, &ctx.connection.sender);
    // Fix all waits on the user, so it answers from its own task. [FIXALL-LSP]
    let sidecars = [ctx.csharp, ctx.fsharp];
    if code_actions::command::dispatch(host, &req, runtime, sidecars, sender) {
        return Ok(());
    }
    // Vulnerable-package fixes and fix-all run off the request loop (#651, #650).
    if nuget::vulnerability::fix_all::dispatch(host, &req, runtime, sidecars, sender) {
        return Ok(());
    }
    if nuget::vulnerability::command::dispatch(host, &req, runtime, sidecars, sender) {
        return Ok(());
    }
    if ctx.explorer.take(&req) {
        return Ok(());
    }
    // The network, the `dotnet` CLI and a restore never hold the loop (#237).
    let Some(req) = nuget::off_loop::take(host, req, runtime.handle(), sender, sidecars) else {
        return Ok(());
    };
    let (id, method) = (req.id.clone(), req.method.clone());
    let document_uri = request_document_uri(&req.params);
    let result = route(req, ctx);
    // BEFORE the response is sent: a semantic answer computed from an
    // upgraded tier-1 compilation must never reach the editor while the
    // published diagnostics still show the tier-2 placeholder.
    // [SCRIPT-FILEBASED-REFERENCES-FALLBACK], [DIAG-PUSH-GATE]
    if result.is_ok() && reveals_semantic_state(&method) {
        converge_provisional_publication(
            host,
            document_uri.as_ref(),
            runtime.handle(),
            ctx.csharp,
            ctx.fsharp,
            sender,
        );
    }
    sender.send(Message::Response(request_response(id, &method, result)))?;
    Ok(())
}

/// Hand `req` to the route that owns its method. Every document query a
/// compiler answers left for the shared dispatcher before this.
fn route(req: Request, ctx: RequestContext<'_>) -> Result<serde_json::Value> {
    let sidecar = pick_sidecar(ctx.host, &req, ctx.csharp, ctx.fsharp);
    workspace_route(req, ctx, sidecar).unwrap_or_else(|req| handle_custom_request(req, ctx))
}

/// Workspace symbols, the active target framework ([NETFX-CONTEXT]) and
/// solution loading.
fn workspace_route(
    req: Request,
    ctx: RequestContext<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Routed {
    let host = ctx.host;
    let RequestContext {
        parsers,
        connection,
        runtime,
        csharp,
        fsharp,
        ..
    } = ctx;
    Ok(match req.method.as_str() {
        WorkspaceSymbolRequest::METHOD => {
            workspace_symbol_query::handle(host, req, parsers, runtime, fsharp)
        }
        "sharplsp/setTargetFramework" => target_framework::handle_set(req, runtime, sidecar)
            .and_then(|switched| {
                host.memo.invalidate();
                republish_open_diagnostics(host, runtime, csharp, fsharp, connection);
                switched.announce(host, &connection.sender)
            }),
        "sharplsp/loadSolution" => {
            solution_load::handle(host, req, runtime, [csharp, fsharp], connection)
        }
        _ => return Err(req),
    })
}

/// Build the shared success/error response for foreground and background requests.
pub(crate) fn request_response(
    id: lsp_server::RequestId,
    method: &str,
    result: Result<serde_json::Value>,
) -> Response {
    match result {
        Ok(value) => Response::new_ok(id, value),
        Err(e) => {
            error!(method = %method, "Request failed: {e:#}");
            Response::new_err(
                id,
                crate::error_code_i32(lsp_server::ErrorCode::InternalError),
                format!("{e:#}"),
            )
        }
    }
}

/// The `textDocument.uri` of a request's params, when the request carries one.
pub(crate) fn request_document_uri(params: &serde_json::Value) -> Option<Uri> {
    params
        .get("textDocument")
        .and_then(|document| document.get("uri"))
        .and_then(|uri| uri.as_str())
        .and_then(|raw| raw.parse().ok())
}

/// Whether a request's answer can reveal semantic (sidecar) state — the
/// tier-1 reference upgrade in particular — to the editor. Workspace-scoped
/// and custom requests cannot, so they skip the provisional-publication
/// convergence. [SCRIPT-FILEBASED-REFERENCES-FALLBACK]
fn reveals_semantic_state(method: &str) -> bool {
    method != WorkspaceSymbolRequest::METHOD && !method.starts_with("sharplsp/")
}

// ── Hover and Navigation Pre-validation ───────────────────────────

/// What the input loop alone knows of a request's answer, and where it comes from.
#[derive(Clone, Copy)]
pub(crate) struct Syntax<'a> {
    /// The root of the host state.
    host: &'a Host,
    /// The tree-sitter parsers.
    parsers: &'a TsParsers,
    /// The cached syntax trees of open documents.
    trees: &'a Trees,
    /// The F# sidecar, whose outline the loop draws while its workspace loads.
    fsharp: Option<&'a Arc<SidecarManager>>,
}

impl<'a> Syntax<'a> {
    /// What the loop knows now: its parsers, its trees and the F# sidecar.
    pub(crate) const fn new(
        host: &'a Host,
        parsers: &'a TsParsers,
        trees: &'a Trees,
        fsharp: Option<&'a Arc<SidecarManager>>,
    ) -> Self {
        Self {
            host,
            parsers,
            trees,
            fsharp,
        }
    }
}

/// The answer the syntax tree alone gives a request, so no compiler is asked:
/// `null` for a hover or navigation where the position holds no symbol (hover
/// rejects whitespace and comments; navigation rejects comments and strings),
/// and the whole answer of a syntax query in a language with a grammar.
/// [REFERENCES-ROUTING] [DEFINITION-ROUTING] [HOVER-ROUTING]
pub(crate) fn settled_without_compiler(
    req: &Request,
    syntax: Syntax<'_>,
) -> Option<Result<serde_json::Value>> {
    if semantic::requests::document::SYNTAX.contains(&req.method.as_str()) {
        return syntax_answer(req, syntax);
    }
    let no_symbol = match req.method.as_str() {
        HoverRequest::METHOD => handlers::hover_has_no_symbol(req, syntax.trees),
        method if semantic::requests::handles(method) => {
            handlers::is_non_symbol_position(req, syntax.trees)
        }
        _ => false,
    };
    no_symbol.then(|| {
        debug!(method = %req.method, "skipped: no symbol at the position");
        Ok(serde_json::Value::Null)
    })
}

/// A syntax query's answer from the loop's own tree, or none where a compiler
/// is the parser: Razor has no grammar, and an F# outline is the sidecar's
/// richer FCS items once its workspace is ready (Rust supplies it during
/// loading). Folds, selection ranges and linked tags run on the tree-sitter
/// grammars for C# and F#. [SHARPLSP-FEATURES-NAVIGATION] [RAZOR-ARCHITECTURE-ROUTING]
fn syntax_answer(req: &Request, syntax: Syntax<'_>) -> Option<Result<serde_json::Value>> {
    let Syntax {
        host,
        parsers,
        trees,
        fsharp,
    } = syntax;
    let lang = request_lang(host, req);
    let outline = req.method == DocumentSymbolRequest::METHOD;
    let from_compiler = match lang {
        Some(LangId::Razor) => true,
        Some(LangId::FSharp) => outline && !fsharp.is_some_and(|engine| engine.loading_workspace()),
        _ => false,
    };
    let answer = match req.method.as_str() {
        _ if from_compiler => return None,
        DocumentSymbolRequest::METHOD => handlers::handle_document_symbols,
        FoldingRangeRequest::METHOD => handlers::handle_folding_ranges,
        SelectionRangeRequest::METHOD => handlers::handle_selection_ranges,
        _ => handlers::handle_linked_editing_range,
    };
    Some(answer(host, req.clone(), parsers, trees))
}

// ── Language-Based Sidecar Routing ────────────────────────────────

/// Pick the correct sidecar (C# or F#) based on the request's document URI.
pub(crate) fn pick_sidecar<'a>(
    host: &Host,
    req: &Request,
    csharp: Option<&'a Arc<SidecarManager>>,
    fsharp: Option<&'a Arc<SidecarManager>>,
) -> Option<&'a Arc<SidecarManager>> {
    extract_document_uri(req).map_or(csharp, |uri| sidecar_for_uri(host, &uri, csharp, fsharp))
}

/// Pick primary + fallback sidecar for cross-language navigation.
///
/// Primary is chosen by document language. Fallback is the other sidecar,
/// used when the primary can't resolve the symbol (cross-language reference).
pub(crate) fn pick_sidecar_with_fallback<'a>(
    host: &Host,
    req: &Request,
    csharp: Option<&'a Arc<SidecarManager>>,
    fsharp: Option<&'a Arc<SidecarManager>>,
) -> (
    Option<&'a Arc<SidecarManager>>,
    Option<&'a Arc<SidecarManager>>,
) {
    let uri = extract_document_uri(req);
    let (primary, fallback) = match uri
        .as_ref()
        .map(|uri| crate::document_kind::Engine::of_uri(uri, &host.templates))
    {
        Some(Some(crate::document_kind::Engine::FSharp)) => (fsharp, csharp),
        Some(Some(crate::document_kind::Engine::CSharp)) | None => (csharp, fsharp),
        Some(None) => (None, None),
    };
    // A compiler nothing was opened in holds no cross-language symbols; asking
    // it would only spawn it in a workspace without its language (#662).
    // Implements [SIDECAR-LANGUAGE-GATE].
    (
        primary,
        fallback.filter(|sidecar| sidecar.workspace_open_requested()),
    )
}

/// Extract the document URI from a request's params (best-effort).
///
/// Checks `params.textDocument.uri` first, then `params.item.uri` (call- and
/// type-hierarchy incoming/outgoing/super/subtype requests carry the URI inside
/// the hierarchy item, not a `textDocument`), then falls back to
/// `params.data.uri` for code-action-resolve requests. Without the `item`
/// fallback, F# hierarchy follow-up requests misroute to the C# sidecar.
pub(crate) fn extract_document_uri(req: &Request) -> Option<Uri> {
    nested_uri(&req.params, "textDocument")
        .or_else(|| nested_uri(&req.params, "item"))
        .or_else(|| nested_uri(&req.params, "data"))
}

/// The language of the document a request targets (by file extension).
fn request_lang(host: &Host, req: &Request) -> Option<LangId> {
    extract_document_uri(req).and_then(|uri| LangId::from_uri(&uri, &host.templates))
}

/// Parse `params.<outer>.uri` into a [`Uri`], if present and valid.
fn nested_uri(params: &serde_json::Value, outer: &str) -> Option<Uri> {
    params
        .get(outer)
        .and_then(|value| value.get("uri"))
        .and_then(|value| value.as_str())
        .and_then(|raw| raw.parse::<Uri>().ok())
}
