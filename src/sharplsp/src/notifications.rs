//! Document lifecycle notifications (open, change, save, close) and the lazy
//! single-file workspace open that precedes the first one.

use std::sync::Arc;

use lsp_server::{Connection, Notification};
use lsp_types::Uri;
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument,
    Notification as _,
};
use tracing::{debug, info, warn};

use crate::diagnostic_publish::{sidecar_for_uri, trigger_diagnostics};
use crate::document_kind::{DocumentKind, Engine};
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::{LangId, Trees, TsParsers};
use crate::{diagnostics, paths, pull_diagnostics, semantic, semantic_tokens, workspace_open};

/// Everything a document notification touches: the host's own document state
/// and the channels that carry its consequences to the sidecars and the client.
pub(crate) struct DocumentContext<'a> {
    /// Tree-sitter parsers for the host's syntax features.
    pub(crate) parsers: &'a TsParsers,
    /// Cached syntax trees per open document.
    pub(crate) trees: &'a mut Trees,
    /// The root of the host state.
    pub(crate) host: &'a Host,
    /// The client connection diagnostics publish to.
    pub(crate) connection: &'a Connection,
    /// The async runtime sidecar traffic runs on.
    pub(crate) runtime: &'a tokio::runtime::Runtime,
    /// C# then F# sidecar, each absent when disabled.
    pub(crate) sidecars: [Option<&'a Arc<SidecarManager>>; 2],
}

/// Dispatch an incoming LSP notification (open, change, save, close).
pub(crate) fn handle(notif: Notification, ctx: &mut DocumentContext<'_>) {
    match notif.method.as_str() {
        DidOpenTextDocument::METHOD => {
            if let Ok(params) = serde_json::from_value(notif.params) {
                opened(params, ctx);
            }
        }
        DidChangeTextDocument::METHOD => {
            if let Ok(params) = serde_json::from_value(notif.params) {
                changed(params, ctx);
            }
        }
        DidSaveTextDocument::METHOD => {
            if let Ok(params) =
                serde_json::from_value::<lsp_types::DidSaveTextDocumentParams>(notif.params)
            {
                debug!("Saved: {}", params.text_document.uri.as_str());
                trigger(&params.text_document.uri, ctx);
            }
        }
        DidCloseTextDocument::METHOD => {
            if let Ok(params) =
                serde_json::from_value::<lsp_types::DidCloseTextDocumentParams>(notif.params)
            {
                closed(params.text_document.uri, ctx);
            }
        }
        _ => {
            // Ignore unknown notifications per LSP spec.
        }
    }
}

/// A document opened: record its text and sync it everywhere.
fn opened(params: lsp_types::DidOpenTextDocumentParams, ctx: &mut DocumentContext<'_>) {
    let host = ctx.host;
    let doc = params.text_document;
    if let Ok(path) = paths::uri_to_path(doc.uri.as_str()) {
        host.set_active_document(Some(path));
    }
    debug!("Opened: {}", doc.uri.as_str());
    pull_diagnostics::state::begin_change(host);
    ctx.host
        .vfs
        .open(doc.uri.clone(), doc.version, doc.text.clone());
    sync_document(&doc.uri, &doc.text, ctx);
}

/// A document changed under full sync: the last content change is the whole text.
fn changed(params: lsp_types::DidChangeTextDocumentParams, ctx: &mut DocumentContext<'_>) {
    let host = ctx.host;
    let uri = params.text_document.uri;
    let version = params.text_document.version;
    debug!("Changed: {} (v{version})", uri.as_str());
    let Some(change) = params.content_changes.into_iter().next_back() else {
        return;
    };
    pull_diagnostics::state::begin_change(host);
    ctx.host.vfs.change(&uri, version, change.text.clone());
    sync_document(&uri, &change.text, ctx);
    // A memoized answer can point into the edited file from any other, and one
    // asked before the compiler had this text must not outlive it. [DEFINITION-CACHE]
    ctx.host.memo.invalidate();
}

/// Re-parse the new text, hand it to the document's own sidecar and refresh
/// its diagnostics. Routing by language is essential: without it F# edits
/// never reach the F# sidecar, which then resolves hover/completion against
/// stale on-disk text.
fn sync_document(uri: &Uri, text: &str, ctx: &mut DocumentContext<'_>) {
    let host = ctx.host;
    reparse(host, ctx.parsers, ctx.trees, uri, text);
    let [csharp, fsharp] = ctx.sidecars;
    if let Ok(file_path) = paths::uri_to_path(uri.as_str()) {
        let sidecar = sidecar_for_uri(host, uri, csharp, fsharp);
        semantic::notify_did_change(&file_path, text, ctx.runtime, sidecar);
    }
    trigger(uri, ctx);
}

/// Refresh one document's diagnostics.
fn trigger(uri: &Uri, ctx: &DocumentContext<'_>) {
    let host = ctx.host;
    let [csharp, fsharp] = ctx.sidecars;
    trigger_diagnostics(host, uri, ctx.runtime, csharp, fsharp, ctx.connection);
}

/// Forget a closed document, then reload its disk text and refresh its
/// diagnostics under the pull model, or clear what the push model published.
fn closed(uri: Uri, ctx: &mut DocumentContext<'_>) {
    let host = ctx.host;
    debug!("Closed: {}", uri.as_str());
    pull_diagnostics::state::release_closed(host, &uri);
    ctx.host.vfs.close(&uri);
    drop(ctx.trees.remove(&uri));
    semantic_tokens::forget(host, uri.as_str());
    // A close hands the file back to disk whatever way the client takes its
    // diagnostics: the compiler must not keep answering from text nobody
    // edits any more. [HOVER-FSHARP-OVERLAY] (#753)
    if let Err(error) = pull_diagnostics::changes::closed(host, &uri, ctx.runtime, ctx.sidecars) {
        warn!(%error, "Closed document could not reload disk text");
    }
    if pull_diagnostics::state::is_pull(host) {
        trigger(&uri, ctx);
    } else if let Err(err) = diagnostics::clear(host, &ctx.connection.sender, uri) {
        warn!("Failed to clear diagnostics: {err:#}");
    }
}

/// Re-parse a document with tree-sitter and cache the result.
///
/// `textDocument/didChange` with full sync replaces the entire text, so nothing says
/// which of the old tree's nodes still hold: the parse is a fresh one. Requests answer
/// from this tree, so no text is parsed twice.
fn reparse(host: &Host, parsers: &TsParsers, trees: &mut Trees, uri: &Uri, source: &str) {
    let Some(lang) = LangId::from_uri(uri, &host.templates).filter(|lang| lang.has_grammar())
    else {
        return;
    };
    match parsers.parse(lang, source) {
        Ok(tree) => {
            drop(trees.insert(uri, tree));
        }
        Err(e) => {
            // Remove stale tree so request handlers don't use a mismatched
            // old tree with the updated VFS content.
            drop(trees.remove(uri));
            warn!("tree-sitter parse failed for {}: {e:#}", uri.as_str());
        }
    }
}

/// Lazily open a document's own workspace in a compiler nothing was opened in:
/// no workspace root was supplied, or the client has not settled a solution
/// yet. It goes through the same `start_sidecar` path as an eager open, so
/// analyzers, diagnostics and health monitoring are wired identically.
///
/// A document no compiler reads opens nothing, so opening a `.md` or `.json`
/// first never keeps a later source file from loading, and each language's
/// compiler waits for its own first document. Implements [SCRIPT-ROUTE-LAZY].
pub(crate) fn init_workspace_for_file(
    notif: &Notification,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    follow_up: workspace_open::OpenFollowUp,
) {
    let Some(file_path) = opened_document_path(notif) else {
        return;
    };
    let waiting = sidecar_for_path(&file_path, sidecars)
        .filter(|sidecar| !sidecar.workspace_open_requested());
    let Some(sidecar) = waiting else {
        return;
    };
    // The sidecar is given the FILE PATH, not its parent directory. Sending a directory is what
    // forces the sidecar to glob the folder and compile unrelated programs together.
    // Implements [SCRIPT-ROUTE-TARGET]; health monitoring waits for the open ([SCRIPT-ROUTE-HEALTH]).
    info!("No workspace opened — opening single-document workspace for {file_path}");
    let target = std::path::PathBuf::from(file_path);
    workspace_open::start_sidecar(Some(sidecar), Some(&target), follow_up, runtime);
}

/// Extract the file path from a `textDocument/didOpen` notification.
fn opened_document_path(notif: &Notification) -> Option<String> {
    let params =
        serde_json::from_value::<lsp_types::DidOpenTextDocumentParams>(notif.params.clone())
            .ok()?;
    paths::uri_to_path(params.text_document.uri.as_str()).ok()
}

/// The sidecar that opens a workspace for a document, from its kind: a
/// document no compiler reads, and a signature file no project owns, has none.
/// No workspace root was supplied here, so the cone walk has no such boundary.
/// Implements [SCRIPT-DETECT], [SCRIPT-CONE] and [SCRIPT-FSX-FSI].
fn sidecar_for_path<'a>(
    file_path: &str,
    [csharp, fsharp]: [Option<&'a Arc<SidecarManager>>; 2],
) -> Option<&'a Arc<SidecarManager>> {
    let kind = DocumentKind::of(std::path::Path::new(file_path), None);
    debug!(?kind, "Document classified");
    match kind.engine()? {
        Engine::CSharp => csharp,
        Engine::FSharp => fsharp,
    }
}
