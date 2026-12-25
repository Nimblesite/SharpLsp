//! Document queries a compiler answers besides hover, navigation and the
//! editor queries: the outline of an F# or Razor document, a Razor document's
//! folds, selection ranges and linked tags, the prepare step of a rename, the
//! workspace symbol search and the extension's own compiler requests. They run
//! off the input loop like the rest, so a compiler busy with one never keeps the
//! loop from reading the next message (#237). A document's own change does not
//! end them, since clients ask again after an edit, and one a reload ended is
//! asked again: no compiler keeps state for any of them.
//! Implements [SHARPLSP-ARCHITECTURE-ROUTING].

use std::sync::Arc;

use anyhow::Result;
use lsp_server::Request;
use lsp_types::request::{
    DocumentSymbolRequest, FoldingRangeRequest, LinkedEditingRange, PrepareRenameRequest,
    Request as _, SelectionRangeRequest, WorkspaceSymbolRequest,
};
use serde_json::Value;

use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::utils::Caller;
use crate::{
    document_symbols, member_navigation, project_sources, razor, semantic, target_framework,
    workspace_symbol_query,
};

/// The syntax queries: the input loop answers them from its own tree where
/// the document's language has a grammar, and a compiler answers the rest.
pub(crate) const SYNTAX: [&str; 4] = [
    DocumentSymbolRequest::METHOD,
    FoldingRangeRequest::METHOD,
    SelectionRangeRequest::METHOD,
    LinkedEditingRange::METHOD,
];

/// The editor extension's own requests that only ask a compiler: the status
/// bar's framework on every editor switch, a Razor document's HTML on every
/// completion, an F# project's compile order and the next or previous member.
const EXTENSION: [&str; 4] = [
    "sharplsp/adjacentMember",
    "sharplsp/targetFramework",
    razor::HTML_PROJECTION,
    "sharplsp/project/compileItems",
];

/// Whether `method` is answered here.
pub(crate) fn owns(method: &str) -> bool {
    let editor = [PrepareRenameRequest::METHOD, WorkspaceSymbolRequest::METHOD];
    SYNTAX.contains(&method) || editor.contains(&method) || EXTENSION.contains(&method)
}

/// Answer one of the queries [`owns`] names through the compiler that owns
/// its document, the first of `engines`, or the C# or F# one that follows it.
pub(super) fn answer(
    host: &Host,
    req: Request,
    caller: Caller<'_>,
    [sidecar, csharp, fsharp]: [Option<&Arc<SidecarManager>>; 3],
) -> Result<Value> {
    match req.method.as_str() {
        WorkspaceSymbolRequest::METHOD => workspace_symbol_query::handle(host, req, caller, fsharp),
        "sharplsp/adjacentMember" => member_navigation::handle(req, host, caller, [csharp, fsharp]),
        "sharplsp/targetFramework" => target_framework::handle_get(req, caller, sidecar),
        razor::HTML_PROJECTION => razor::handle_html_projection(req, caller, csharp),
        "sharplsp/project/compileItems" => {
            project_sources::handle_compile_items(req, caller, fsharp)
        }
        DocumentSymbolRequest::METHOD => document_symbols::handle_via_sidecar(req, caller, sidecar),
        FoldingRangeRequest::METHOD => razor::handle_folding_ranges(req, caller, sidecar),
        SelectionRangeRequest::METHOD => razor::handle_selection_ranges(req, caller, sidecar),
        LinkedEditingRange::METHOD => razor::handle_linked_editing_range(req, caller, sidecar),
        // [RENAME-PREPARE]
        _ => semantic::rename::handle_prepare_rename(req, caller, sidecar),
    }
}
