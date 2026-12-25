//! Document queries a compiler answers besides hover, navigation and the
//! editor queries: the outline of an F# or Razor document, a Razor document's
//! folds, selection ranges and linked tags, and the resolve and prepare steps
//! of completion, code actions and rename. They run off the input loop like
//! the rest, so a compiler busy with one never keeps the loop from reading the
//! next message (#237). A document's own change does not end them: clients
//! ask again after an edit, and a resolve belongs to the item the user chose.
//! Implements [SHARPLSP-ARCHITECTURE-ROUTING].

use std::sync::Arc;

use anyhow::Result;
use lsp_server::Request;
use lsp_types::request::{
    CodeActionResolveRequest, DocumentSymbolRequest, FoldingRangeRequest, LinkedEditingRange,
    PrepareRenameRequest, Request as _, ResolveCompletionItem, SelectionRangeRequest,
};
use serde_json::Value;

use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::utils::Caller;
use crate::{code_actions, document_symbols, razor, semantic};

/// The syntax queries: the input loop answers them from its own tree where
/// the document's language has a grammar, and a compiler answers the rest.
pub(crate) const SYNTAX: [&str; 4] = [
    DocumentSymbolRequest::METHOD,
    FoldingRangeRequest::METHOD,
    SelectionRangeRequest::METHOD,
    LinkedEditingRange::METHOD,
];

/// The steps that follow a completion, a code action or a rename request.
const STEPS: [&str; 3] = [
    ResolveCompletionItem::METHOD,
    PrepareRenameRequest::METHOD,
    CodeActionResolveRequest::METHOD,
];

/// Whether `method` is answered here.
pub(crate) fn owns(method: &str) -> bool {
    SYNTAX.contains(&method) || STEPS.contains(&method)
}

/// Answer one of the queries [`owns`] names through the compiler that owns
/// its document.
pub(super) fn answer(
    host: &Host,
    req: Request,
    caller: Caller<'_>,
    sidecar: Option<&Arc<SidecarManager>>,
) -> Result<Value> {
    match req.method.as_str() {
        DocumentSymbolRequest::METHOD => document_symbols::handle_via_sidecar(req, caller, sidecar),
        FoldingRangeRequest::METHOD => razor::handle_folding_ranges(req, caller, sidecar),
        SelectionRangeRequest::METHOD => razor::handle_selection_ranges(req, caller, sidecar),
        LinkedEditingRange::METHOD => razor::handle_linked_editing_range(req, caller, sidecar),
        ResolveCompletionItem::METHOD => {
            semantic::completion::handle_completion_resolve(req, caller, sidecar)
        }
        // [RENAME-PREPARE]
        PrepareRenameRequest::METHOD => {
            semantic::rename::handle_prepare_rename(req, caller, sidecar)
        }
        _ => code_actions::handle_code_action_resolve(host, req, caller.runtime, sidecar),
    }
}
