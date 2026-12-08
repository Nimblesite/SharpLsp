//! Request routing: every `textDocument/*`, `workspace/*` and `sharplsp/*`
//! request is matched here and handed to its feature module, with the
//! sidecar chosen by the document's language. [SHARPLSP-ARCHITECTURE-ROUTING]

use std::sync::Arc;

use anyhow::Result;
use lsp_server::{Connection, Message, Request, Response};
use lsp_types::{
    Uri,
    request::{
        CallHierarchyIncomingCalls, CallHierarchyOutgoingCalls, CallHierarchyPrepare,
        CodeActionRequest, CodeActionResolveRequest, Completion, DocumentDiagnosticRequest,
        DocumentSymbolRequest, FoldingRangeRequest, HoverRequest, InlayHintRequest,
        LinkedEditingRange, PrepareRenameRequest, Request as _, ResolveCompletionItem,
        SelectionRangeRequest, SemanticTokensFullDeltaRequest, SemanticTokensFullRequest,
        SemanticTokensRangeRequest, SignatureHelpRequest, TypeHierarchyPrepare,
        TypeHierarchySubtypes, TypeHierarchySupertypes, WorkspaceDiagnosticRequest,
        WorkspaceSymbolRequest,
    },
};
use tracing::{debug, error};

use crate::diagnostic_publish::{
    converge_provisional_publication, republish_open_diagnostics, sidecar_for_uri,
};
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::{LangId, Trees, TsParsers};
use crate::vfs::Vfs;
use crate::{
    call_hierarchy, code_actions, document_symbols, handlers, hierarchy, inlay_hints, nuget, razor,
    semantic, semantic_tokens, signature_help, solution_load, target_framework, type_hierarchy,
    workspace_symbol_query,
};

mod custom;

use custom::handle_custom_request;

/// What every route reads besides the request itself.
#[derive(Clone, Copy)]
pub(crate) struct RequestContext<'a> {
    /// The shared document store.
    pub(crate) vfs: &'a Arc<Vfs>,
    /// The tree-sitter parsers.
    pub(crate) parsers: &'a TsParsers,
    /// The cached syntax trees of open documents.
    pub(crate) trees: &'a Trees,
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
    let (method, started) = (req.method.clone(), std::time::Instant::now());
    let answered = crate::telemetry::request_span(&method).in_scope(|| handle_request(req, ctx));
    crate::telemetry::record_request(&method, started.elapsed(), answered.is_ok());
    answered
}

/// Dispatch an incoming LSP request to the appropriate handler.
fn handle_request(req: Request, ctx: RequestContext<'_>) -> Result<()> {
    let (runtime, sender) = (ctx.runtime, &ctx.connection.sender);
    // `MSBuild` code actions answer from their own task. [PKG-VULN-FIX]
    if nuget::vulnerability::spawn_msbuild_actions(&req, runtime, sender) {
        return Ok(());
    }
    // Fix all waits on the user, so it answers from its own task. [FIXALL-LSP]
    let sidecars = [ctx.csharp, ctx.fsharp];
    if code_actions::command::dispatch(&req, runtime, sidecars, ctx.vfs, sender) {
        return Ok(());
    }
    // Vulnerable-package fixes and fix-all run off the request loop (#651, #650).
    if nuget::vulnerability::fix_all::dispatch(&req, runtime, sidecars, ctx.vfs, sender) {
        return Ok(());
    }
    if nuget::vulnerability::command::dispatch(&req, runtime, sidecars, sender) {
        return Ok(());
    }
    if ctx.explorer.take(&req) {
        return Ok(());
    }
    let (id, method) = (req.id.clone(), req.method.clone());
    let document_uri = request_document_uri(&req.params);
    let result = route(req, ctx);
    // BEFORE the response is sent: a semantic answer computed from an
    // upgraded tier-1 compilation must never reach the editor while the
    // published diagnostics still show the tier-2 placeholder.
    // [SCRIPT-FILEBASED-REFERENCES-FALLBACK], [DIAG-PUSH-GATE]
    if result.is_ok() && reveals_semantic_state(&method) {
        converge_provisional_publication(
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

/// Hand `req` to the first route that owns its method; the sidecar that owns
/// the request's document serves every semantic route.
fn route(req: Request, ctx: RequestContext<'_>) -> Result<serde_json::Value> {
    let sidecar = pick_sidecar(&req, ctx.csharp, ctx.fsharp);
    syntax_route(req, ctx, sidecar)
        .or_else(|req| semantic_route(req, ctx, sidecar))
        .or_else(|req| hierarchy_route(req, ctx, sidecar))
        .or_else(|req| workspace_route(req, ctx, sidecar))
        .unwrap_or_else(|req| handle_custom_request(req, ctx))
}

/// Syntax-only (tree-sitter, Rust) for C#; documentSymbol for F# is
/// served by the sidecar's richer FCS items once its workspace is ready.
/// During loading, Rust supplies the outline. The other syntax features — foldingRange,
/// selectionRange, linkedEditingRange — run on the F# tree-sitter grammar for
/// both languages. Razor has no grammar, so the C# sidecar answers every one
/// of its syntax requests, selection ranges chained out to the whole document.
/// [SHARPLSP-FEATURES-NAVIGATION] [RAZOR-ARCHITECTURE-ROUTING]
fn syntax_route(
    req: Request,
    ctx: RequestContext<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Routed {
    let RequestContext {
        vfs,
        parsers,
        trees,
        runtime,
        csharp,
        ..
    } = ctx;
    let razor = request_lang(&req) == Some(LangId::Razor);
    Ok(match req.method.as_str() {
        DocumentSymbolRequest::METHOD => match request_lang(&req) {
            Some(LangId::FSharp) if sidecar.is_some_and(|engine| engine.loading_workspace()) => {
                handlers::handle_document_symbols(req, vfs, parsers, trees)
            }
            Some(LangId::FSharp | LangId::Razor) => {
                document_symbols::handle_via_sidecar(req, runtime, sidecar)
            }
            _ => handlers::handle_document_symbols(req, vfs, parsers, trees),
        },
        FoldingRangeRequest::METHOD if razor => razor::handle_folding_ranges(req, runtime, csharp),
        SelectionRangeRequest::METHOD if razor => {
            razor::handle_selection_ranges(req, runtime, csharp)
        }
        LinkedEditingRange::METHOD if razor => {
            razor::handle_linked_editing_range(req, runtime, csharp)
        }
        FoldingRangeRequest::METHOD => handlers::handle_folding_ranges(req, vfs, parsers, trees),
        SelectionRangeRequest::METHOD => {
            handlers::handle_selection_ranges(req, vfs, parsers, trees)
        }
        LinkedEditingRange::METHOD => {
            handlers::handle_linked_editing_range(req, vfs, parsers, trees)
        }
        _ => return Err(req),
    })
}

/// Completion, tokens, hints, signatures, rename and code actions: the
/// document's own compiler answers. No formatting route: `CSharpier` and
/// Fantomas own it (`docs/designs/FORMATTING.md`).
fn semantic_route(
    req: Request,
    ctx: RequestContext<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Routed {
    let RequestContext { vfs, runtime, .. } = ctx;
    Ok(match req.method.as_str() {
        Completion::METHOD => {
            if serde_json::from_value(req.params.clone())
                .is_ok_and(|params| razor::is_markup_trigger_outside_razor(&params))
            {
                Ok(serde_json::Value::Null)
            } else {
                semantic::completion::handle_completion(req, runtime, sidecar, vfs)
            }
        }
        ResolveCompletionItem::METHOD => {
            semantic::completion::handle_completion_resolve(req, runtime, sidecar)
        }
        SemanticTokensFullRequest::METHOD => semantic_tokens::handle_full(req, runtime, sidecar),
        SemanticTokensRangeRequest::METHOD => semantic_tokens::handle_range(req, runtime, sidecar),
        SemanticTokensFullDeltaRequest::METHOD => {
            semantic_tokens::handle_delta(req, runtime, sidecar)
        }
        InlayHintRequest::METHOD => inlay_hints::handle_inlay_hint(req, runtime, sidecar, vfs),
        // [SHARPLSP-FEATURES-INTELLIGENCE]
        SignatureHelpRequest::METHOD => signature_help::handle(req, runtime, sidecar),
        // [RENAME-PREPARE], [RENAME-APPLY], [RENAME-CROSSLANGUAGE]
        PrepareRenameRequest::METHOD => {
            semantic::rename::handle_prepare_rename(req, runtime, sidecar)
        }
        CodeActionRequest::METHOD => code_actions::handle_code_action(req, runtime, sidecar),
        CodeActionResolveRequest::METHOD => {
            code_actions::handle_code_action_resolve(req, runtime, sidecar, vfs)
        }
        _ => return Err(req),
    })
}

/// Call and type hierarchies.
fn hierarchy_route(
    req: Request,
    ctx: RequestContext<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Routed {
    let runtime = ctx.runtime;
    Ok(match req.method.as_str() {
        CallHierarchyPrepare::METHOD => {
            hierarchy::handle_prepare(req, runtime, sidecar, call_hierarchy::map_hierarchy_item)
        }
        CallHierarchyIncomingCalls::METHOD => {
            hierarchy::handle_related(req, runtime, sidecar, call_hierarchy::incoming_call)
        }
        CallHierarchyOutgoingCalls::METHOD => {
            hierarchy::handle_related(req, runtime, sidecar, call_hierarchy::outgoing_call)
        }
        TypeHierarchyPrepare::METHOD => hierarchy::handle_prepare(
            req,
            runtime,
            sidecar,
            type_hierarchy::map_type_hierarchy_item,
        ),
        TypeHierarchySupertypes::METHOD | TypeHierarchySubtypes::METHOD => {
            hierarchy::handle_related(
                req,
                runtime,
                sidecar,
                type_hierarchy::map_type_hierarchy_item,
            )
        }
        _ => return Err(req),
    })
}

/// Workspace symbols, the active target framework ([NETFX-CONTEXT]) and
/// solution loading.
fn workspace_route(
    req: Request,
    ctx: RequestContext<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Routed {
    let RequestContext {
        vfs,
        parsers,
        connection,
        runtime,
        csharp,
        fsharp,
        ..
    } = ctx;
    Ok(match req.method.as_str() {
        WorkspaceSymbolRequest::METHOD => {
            workspace_symbol_query::handle(req, parsers, vfs, runtime, fsharp)
        }
        "sharplsp/targetFramework" => target_framework::handle_get(req, runtime, sidecar),
        "sharplsp/setTargetFramework" => target_framework::handle_set(req, runtime, sidecar)
            .and_then(|switched| {
                crate::semantic_memo::memo().invalidate();
                republish_open_diagnostics(vfs, runtime, csharp, fsharp, connection);
                switched.announce(&connection.sender)
            }),
        "sharplsp/loadSolution" => {
            solution_load::handle(req, runtime, [csharp, fsharp], connection, vfs)
        }
        _ => return Err(req),
    })
}

/// Build the shared success/error response for foreground and background requests.
fn request_response(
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
/// tier-1 reference upgrade in particular — to the editor. Syntax-only,
/// pull-diagnostic, workspace-scoped, and custom requests cannot, so they
/// skip the provisional-publication convergence.
/// [SCRIPT-FILEBASED-REFERENCES-FALLBACK]
fn reveals_semantic_state(method: &str) -> bool {
    !matches!(
        method,
        DocumentSymbolRequest::METHOD
            | FoldingRangeRequest::METHOD
            | SelectionRangeRequest::METHOD
            | LinkedEditingRange::METHOD
            | DocumentDiagnosticRequest::METHOD
            | WorkspaceDiagnosticRequest::METHOD
            | WorkspaceSymbolRequest::METHOD
    ) && !method.starts_with("sharplsp/")
}

// ── Hover and Navigation Pre-validation ───────────────────────────

/// The answer the syntax tree alone gives a hover or navigation request:
/// `null` where the position holds no symbol, so no compiler is asked. Hover
/// rejects whitespace and comments; navigation rejects comments and strings.
/// [REFERENCES-ROUTING] [DEFINITION-ROUTING] [HOVER-ROUTING]
pub(crate) fn settled_without_compiler(req: &Request, trees: &Trees) -> Option<serde_json::Value> {
    let no_symbol = match req.method.as_str() {
        HoverRequest::METHOD => handlers::hover_has_no_symbol(req, trees),
        method if semantic::requests::handles(method) => {
            handlers::is_non_symbol_position(req, trees)
        }
        _ => false,
    };
    no_symbol.then(|| {
        debug!(method = %req.method, "skipped: no symbol at the position");
        serde_json::Value::Null
    })
}

// ── Language-Based Sidecar Routing ────────────────────────────────

/// Pick the correct sidecar (C# or F#) based on the request's document URI.
pub(crate) fn pick_sidecar<'a>(
    req: &Request,
    csharp: Option<&'a Arc<SidecarManager>>,
    fsharp: Option<&'a Arc<SidecarManager>>,
) -> Option<&'a Arc<SidecarManager>> {
    extract_document_uri(req).map_or(csharp, |uri| sidecar_for_uri(&uri, csharp, fsharp))
}

/// Pick primary + fallback sidecar for cross-language navigation.
///
/// Primary is chosen by document language. Fallback is the other sidecar,
/// used when the primary can't resolve the symbol (cross-language reference).
pub(crate) fn pick_sidecar_with_fallback<'a>(
    req: &Request,
    csharp: Option<&'a Arc<SidecarManager>>,
    fsharp: Option<&'a Arc<SidecarManager>>,
) -> (
    Option<&'a Arc<SidecarManager>>,
    Option<&'a Arc<SidecarManager>>,
) {
    let uri = extract_document_uri(req);
    let (primary, fallback) = match uri.as_ref().map(crate::document_kind::Engine::of_uri) {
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
fn extract_document_uri(req: &Request) -> Option<Uri> {
    nested_uri(&req.params, "textDocument")
        .or_else(|| nested_uri(&req.params, "item"))
        .or_else(|| nested_uri(&req.params, "data"))
}

/// The language of the document a request targets (by file extension).
fn request_lang(req: &Request) -> Option<LangId> {
    extract_document_uri(req).and_then(|uri| LangId::from_uri(&uri))
}

/// Parse `params.<outer>.uri` into a [`Uri`], if present and valid.
fn nested_uri(params: &serde_json::Value, outer: &str) -> Option<Uri> {
    params
        .get(outer)
        .and_then(|value| value.get("uri"))
        .and_then(|value| value.as_str())
        .and_then(|raw| raw.parse::<Uri>().ok())
}
