//! Compiler-backed editor queries that must never block the LSP input loop.
//! [PERF-PROGRESSIVE-LOAD]

use std::sync::Arc;

use anyhow::Result;
use lsp_server::Request;
use lsp_types::request::{
    CodeActionRequest, Completion, InlayHintRequest, Request as _, SemanticTokensFullDeltaRequest,
    SemanticTokensFullRequest, SemanticTokensRangeRequest, SignatureHelpRequest,
};
use serde_json::Value;

use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::utils::Caller;
use crate::{
    code_actions, hierarchy, inlay_hints, nuget, razor, semantic, semantic_tokens, signature_help,
};

/// Compiler-dependent editor queries that can wait while input keeps flowing.
const METHODS: [&str; 7] = [
    CodeActionRequest::METHOD,
    Completion::METHOD,
    InlayHintRequest::METHOD,
    SemanticTokensFullRequest::METHOD,
    SemanticTokensRangeRequest::METHOD,
    SemanticTokensFullDeltaRequest::METHOD,
    SignatureHelpRequest::METHOD,
];

/// Every request the shared background dispatcher owns besides hover and navigation.
pub(crate) fn methods() -> impl Iterator<Item = &'static str> {
    METHODS.into_iter().chain(hierarchy::METHODS)
}

/// Run a query on the same cancellable compiler lane as hover and navigation.
pub(super) fn answer(
    host: &Host,
    req: Request,
    caller: Caller<'_>,
    engines: [Option<&Arc<SidecarManager>>; 3],
) -> Result<Value> {
    let [sidecar, ..] = engines;
    match req.method.as_str() {
        CodeActionRequest::METHOD => code_action(host, req, caller, sidecar),
        Completion::METHOD => completion(host, req, caller, sidecar),
        InlayHintRequest::METHOD => inlay_hints::handle_inlay_hint(req, caller, sidecar, &host.vfs),
        SemanticTokensFullRequest::METHOD => semantic_tokens::handle_full(req, caller, sidecar),
        SemanticTokensRangeRequest::METHOD => semantic_tokens::handle_range(req, caller, sidecar),
        SemanticTokensFullDeltaRequest::METHOD => {
            semantic_tokens::handle_delta(req, caller, sidecar)
        }
        SignatureHelpRequest::METHOD => signature_help::handle(req, caller, sidecar),
        method if super::document::owns(method) => {
            super::document::answer(host, req, caller, engines)
        }
        _ => hierarchy::answer(req, caller, sidecar),
    }
}

/// `MSBuild` documents take host vulnerability actions; code files ask the compiler.
/// [PKG-VULN-FIX] [DIAG-ANALYSIS-CANCELLATION] [PERF-PROGRESSIVE-LOAD]
fn code_action(
    host: &Host,
    req: Request,
    caller: Caller<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Result<Value> {
    if let Some(result) = nuget::vulnerability::msbuild_actions(host, &req, caller) {
        return result;
    }
    code_actions::handle_code_action(host, req, caller, sidecar)
}

/// Razor markup triggers belong to its HTML provider outside Razor code.
fn completion(
    host: &Host,
    req: Request,
    caller: Caller<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Result<Value> {
    if serde_json::from_value(req.params.clone())
        .is_ok_and(|params| razor::is_markup_trigger_outside_razor(host, &params))
    {
        return Ok(Value::Null);
    }
    semantic::completion::handle_completion(host, req, caller, sidecar)
}
