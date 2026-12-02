//! Document lifecycle notifications (open, change, save, close) and the lazy
//! single-file workspace open that precedes the first one.

use std::collections::HashMap;
use std::sync::Arc;

use lsp_server::{Connection, Notification};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument,
    Notification as _,
};
use lsp_types::Uri;
use tracing::{info, warn};
use tree_sitter::Tree;

use crate::diagnostic_publish::{sidecar_for_uri, trigger_diagnostics};
use crate::document_kind::{DocumentKind, Engine};
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::{LangId, TsParsers};
use crate::vfs::Vfs;
use crate::{diagnostics, paths, pull_diagnostics, semantic, semantic_tokens, workspace_open};

/// Everything a document notification touches: the host's own document state
/// and the channels that carry its consequences to the sidecars and the client.
pub(crate) struct DocumentContext<'a> {
    /// Open document text.
    pub(crate) vfs: &'a Vfs,
    /// Tree-sitter parsers for the host's syntax features.
    pub(crate) parsers: &'a TsParsers,
    /// Cached syntax trees per open document.
    pub(crate) trees: &'a mut HashMap<Uri, Tree>,
    /// Cached navigation answers, cleared whenever any text moves.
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
                info!("Saved: {}", params.text_document.uri.as_str());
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
    let doc = params.text_document;
    info!("Opened: {}", doc.uri.as_str());
    pull_diagnostics::state::begin_change();
    ctx.vfs.open(doc.uri.clone(), doc.version, doc.text.clone());
    sync_document(&doc.uri, &doc.text, ctx);
}

/// A document changed under full sync: the last content change is the whole text.
fn changed(params: lsp_types::DidChangeTextDocumentParams, ctx: &mut DocumentContext<'_>) {
    let uri = params.text_document.uri;
    let version = params.text_document.version;
    info!("Changed: {} (v{version})", uri.as_str());
    let Some(change) = params.content_changes.into_iter().next_back() else {
        return;
    };
    pull_diagnostics::state::begin_change();
    ctx.vfs.change(&uri, version, change.text.clone());
    sync_document(&uri, &change.text, ctx);
    // A memoized answer can point into the edited file from any other, and one
    // asked before the compiler had this text must not outlive it. [DEFINITION-CACHE]
    crate::semantic_memo::memo().invalidate();
}

/// Re-parse the new text, hand it to the document's own sidecar and refresh
/// its diagnostics. Routing by language is essential: without it F# edits
/// never reach the F# sidecar, which then resolves hover/completion against
/// stale on-disk text.
fn sync_document(uri: &Uri, text: &str, ctx: &mut DocumentContext<'_>) {
    reparse(ctx.parsers, ctx.trees, uri, text);
    let [csharp, fsharp] = ctx.sidecars;
    if let Ok(file_path) = paths::uri_to_path(uri.as_str()) {
        let sidecar = sidecar_for_uri(uri, csharp, fsharp)
            .filter(|sidecar| sidecar.workspace_open_requested() || sidecar.has_workspace());
        semantic::notify_did_change(&file_path, text, ctx.runtime, sidecar);
    }
    trigger(uri, ctx);
}

/// Refresh one document's diagnostics.
fn trigger(uri: &Uri, ctx: &DocumentContext<'_>) {
    let [csharp, fsharp] = ctx.sidecars;
    trigger_diagnostics(uri, ctx.runtime, csharp, fsharp, ctx.connection);
}

/// Forget a closed document, then reload its disk text and refresh its
/// diagnostics under the pull model, or clear what the push model published.
fn closed(uri: Uri, ctx: &mut DocumentContext<'_>) {
    info!("Closed: {}", uri.as_str());
    pull_diagnostics::state::release_closed(&uri);
    ctx.vfs.close(&uri);
    let _ = ctx.trees.remove(&uri);
    semantic_tokens::forget(uri.as_str());
    if pull_diagnostics::state::is_pull() {
        if let Err(error) = pull_diagnostics::changes::closed(&uri, ctx.runtime, ctx.sidecars) {
            warn!(%error, "Closed document could not reload disk text");
        }
        trigger(&uri, ctx);
    } else if let Err(err) = diagnostics::clear(&ctx.connection.sender, uri) {
        warn!("Failed to clear diagnostics: {err:#}");
    }
}

/// Re-parse a document with tree-sitter and cache the result.
///
/// We always do a fresh parse (no old tree) because `textDocument/didChange`
/// with full sync replaces the entire document text. Passing a stale old tree
/// without calling `tree.edit()` causes tree-sitter to reuse invalid byte
/// ranges — producing wrong results for longer content and panicking
/// (index out of bounds) for shorter content.
#[expect(
    clippy::mutable_key_type,
    reason = "lsp_types::Uri Hash/Eq use string repr only"
)]
fn reparse(parsers: &TsParsers, trees: &mut HashMap<Uri, Tree>, uri: &Uri, source: &str) {
    let Some(lang) = LangId::from_uri(uri).filter(|lang| lang.has_grammar()) else {
        return;
    };
    match parsers.parse(lang, source, None) {
        Ok(tree) => {
            let _ = trees.insert(uri.clone(), tree);
        }
        Err(e) => {
            // Remove stale tree so request handlers don't use a mismatched
            // old tree with the updated VFS content.
            let _ = trees.remove(uri);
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
    info!(?kind, "Document classified");
    match kind.engine()? {
        Engine::CSharp => csharp,
        Engine::FSharp => fsharp,
    }
}
