//! Rehydrate compiler inputs before a respawn can answer semantic queries.
//! Implements [DIAG-TRUTH-GUARANTEES]; computed diagnostics remain solely in Salsa.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use anyhow::{Context, Result};
use tracing::{debug, info, warn};

use super::exchange::CompilerRefusal;
use super::{SidecarManager, request_budget};
use crate::document_kind::DocumentKind;
use crate::paths;
use crate::pull_diagnostics::DiagnosticDocument;
use crate::semantic::SidecarDidChangeReq;
use crate::sidecar::transport::FramedTransport;
use crate::tree_sitter_parse::LangId;
use crate::vfs::Vfs;

/// Only desired workspace/policy inputs are retained; editor text stays in VFS.
#[derive(Clone, Default)]
struct Inputs {
    /// Desired workspace selector in its compiler protocol representation.
    workspace: Option<Vec<u8>>,
    /// `SharpLsp` analyzer configuration last supplied to this compiler.
    analyzers: Option<Vec<u8>>,
    /// Compiler analyzer opt-out last supplied to this compiler.
    diagnostics: Option<Vec<u8>>,
}

/// Bounded metadata inputs and weak access to the authoritative editor inputs.
#[derive(Default)]
pub(super) struct SessionInputs {
    /// Independent metadata and heartbeats cannot satisfy deferred bootstrap. [SIDECAR-RECOVERY-METADATA]
    pending: AtomicBool,
    /// Three replaceable protocol inputs, never computed semantic results.
    inputs: Mutex<Inputs>,
    /// The existing VFS owns all editor text and document lifetimes.
    documents: OnceLock<Weak<Vfs>>,
    /// Only the paths to reconcile, coalesced while a solution holds the compiler.
    pending_editor_paths: Mutex<HashSet<String>>,
}

impl SessionInputs {
    /// Replace known input metadata before sending it through the FIFO transport.
    pub(super) fn remember(&self, method: &str, payload: &[u8]) -> Result<()> {
        if !matches!(
            method,
            "workspace/open" | "analyzers/configure" | "diagnostics/configure"
        ) {
            return Ok(());
        }
        let mut inputs = self
            .inputs
            .lock()
            .map_err(|error| anyhow::anyhow!("compiler inputs poisoned: {error}"))?;
        match method {
            "workspace/open" => inputs.workspace = Some(payload.to_vec()),
            "analyzers/configure" => inputs.analyzers = Some(payload.to_vec()),
            "diagnostics/configure" => inputs.diagnostics = Some(payload.to_vec()),
            _ => {}
        }
        drop(inputs);
        Ok(())
    }

    /// Release the synchronous metadata lock before any compiler interaction.
    fn snapshot(&self) -> Result<Inputs> {
        self.inputs
            .lock()
            .map(|inputs| inputs.clone())
            .map_err(|error| anyhow::anyhow!("compiler inputs poisoned: {error}"))
    }

    /// Drain the coalesced paths without retaining the mutex during compiler I/O.
    fn take_editor_paths(&self) -> Result<HashSet<String>> {
        self.pending_editor_paths
            .lock()
            .map(|mut paths| std::mem::take(&mut *paths))
            .map_err(|error| anyhow::anyhow!("pending editor paths poisoned: {error}"))
    }
}

/// These calls can use a compiler before it has a current semantic workspace.
pub(super) fn workspace_independent(method: &str) -> bool {
    matches!(
        method,
        "solution/read"
            | "project/compileItems"
            | "textDocument/documentSymbols"
            | "ping"
            | "analyzers/configure"
            | "diagnostics/configure"
    )
}

impl SidecarManager {
    /// Retain weak access to the single authoritative editor document store.
    pub(crate) fn set_document_source(&self, vfs: &Arc<Vfs>) {
        let _source = self.session.documents.get_or_init(|| Arc::downgrade(vfs));
    }

    /// Let the host parse and accept edits while the compiler opens a workspace.
    /// The next compiler request reconciles the path from the VFS. [PERF-PROGRESSIVE-LOAD]
    pub(crate) fn defer_editor_update(&self, path: &str) -> bool {
        if !self.loading_workspace() {
            return false;
        }
        self.session
            .pending_editor_paths
            .lock()
            .is_ok_and(|mut paths| {
                let _ = paths.insert(path.to_owned());
                true
            })
    }

    /// Whether `path` has a deferred editor update not yet flushed to this compiler.
    pub(crate) fn has_deferred_editor_update(&self, path: &str) -> bool {
        self.session.pending_editor_paths.lock().is_ok_and(|paths| {
            paths
                .iter()
                .any(|held| paths::native_paths_equal(held, path))
        })
    }

    /// Whether compiler-dependent requests would wait for a workspace open.
    pub(crate) fn loading_workspace(&self) -> bool {
        self.workspace.try_lock().is_err()
            || self.open_pending()
            || (self.workspace_open_requested() && !self.workspace_open_finished())
    }

    /// Restore a respawned compiler before answering the queued caller.
    pub(super) async fn request_connected(
        &self,
        connection: &mut Option<FramedTransport>,
        method: &str,
        payload: Vec<u8>,
        budget: Duration,
        fresh: bool,
        cancel: Option<&lspkit_server::CancellationToken>,
    ) -> Result<Vec<u8>> {
        let recovered = self.recovery_required(fresh, method);
        if recovered {
            self.restore_session(connection, method).await?;
        }
        if method != "workspace/open"
            && !workspace_independent(method)
            && let Err(error) = self.reconcile_editor_updates(connection).await
        {
            self.disconnect(connection).await;
            return Err(error);
        }
        let progress_label = connection
            .as_ref()
            .filter(|_| method == "workspace/open")
            .map(FramedTransport::tag_workspace_open);
        let response = self
            .exchange_cancellable(connection, method, payload, budget, cancel)
            .await;
        drop(progress_label);
        let response = response?;
        self.finish_recovery(connection, method, recovered).await?;
        Ok(response)
    }

    /// Read the latest editor state under the transport lock before semantic work.
    /// A close uses disk text and drops the compiler's overlay even during startup.
    async fn reconcile_editor_updates(
        &self,
        connection: &mut Option<FramedTransport>,
    ) -> Result<()> {
        let Some(documents) = self.session.documents.get().and_then(Weak::upgrade) else {
            return Ok(());
        };
        for file_path in self.session.take_editor_paths()? {
            self.reconcile_editor_path(connection, &documents, file_path)
                .await?;
        }
        Ok(())
    }

    /// Apply the latest buffer, or drop the overlay if the document was closed.
    async fn reconcile_editor_path(
        &self,
        connection: &mut Option<FramedTransport>,
        documents: &Vfs,
        file_path: String,
    ) -> Result<()> {
        let (method, text) = match documents.get_content_for_path_canonical(&file_path) {
            Some(text) => ("textDocument/didChange", Ok(text)),
            None => ("textDocument/didClose", std::fs::read_to_string(&file_path)),
        };
        if let Ok(new_text) = text {
            self.replay_overlay(
                connection,
                method,
                &SidecarDidChangeReq {
                    file_path,
                    new_text,
                },
            )
            .await?;
        }
        Ok(())
    }

    /// Workspace-independent protocol operations retain the next semantic caller's replay obligation.
    fn recovery_required(&self, fresh: bool, method: &str) -> bool {
        if fresh && self.ever_connected.swap(true, Ordering::AcqRel) {
            self.session.pending.store(true, Ordering::Release);
        }
        self.session.pending.load(Ordering::Acquire) && !workspace_independent(method)
    }

    /// Explicit workspace replacement replays overlays before its transport becomes semantically ready.
    async fn finish_recovery(
        &self,
        connection: &mut Option<FramedTransport>,
        method: &str,
        recovered: bool,
    ) -> Result<()> {
        if method == "workspace/open"
            && let Err(error) = self.replay_overlays(connection, true).await
        {
            self.disconnect(connection).await;
            return Err(error);
        }
        if recovered {
            self.session.pending.store(false, Ordering::Release);
        }
        Ok(())
    }

    /// A failed restore never exposes an empty workspace: the session stays
    /// unrestored. Only a compiler that stopped answering is dropped; one that
    /// refuses its workspace would refuse it again after every respawn.
    async fn restore_session(
        &self,
        connection: &mut Option<FramedTransport>,
        pending: &str,
    ) -> Result<()> {
        if let Err(error) = self.replay_inputs(connection, pending).await {
            if !error.is::<CompilerRefusal>() {
                self.disconnect(connection).await;
            }
            return Err(error).context("restore compiler workspace inputs");
        }
        info!(sidecar = %self.name, "Compiler session restored");
        // A pull that failed while the compiler was down is never asked again
        // by the client on its own: the restored compiler is a changed engine,
        // so the editor is told to pull again. [DIAG-TRUTH-GUARANTEES]
        crate::pull_diagnostics::state::engine_changed();
        Ok(())
    }

    /// Apply policy before workspace opening, then restore current editor buffers.
    async fn replay_inputs(
        &self,
        connection: &mut Option<FramedTransport>,
        pending: &str,
    ) -> Result<()> {
        let inputs = self.session.snapshot()?;
        for (method, payload) in [
            ("analyzers/configure", inputs.analyzers),
            ("diagnostics/configure", inputs.diagnostics),
        ] {
            if let Some(payload) = payload {
                let _response = self
                    .exchange(connection, method, payload, request_budget(method))
                    .await?;
            }
        }
        if pending == "workspace/open" {
            return Ok(());
        }
        match inputs.workspace.filter(|payload| self.still_opens(payload)) {
            Some(payload) => self.replay_workspace(connection, payload).await,
            None => self.replay_overlays(connection, false).await,
        }
    }

    /// Reopen the remembered workspace and replay buffers, always closing load progress.
    /// [PERF-PROGRESSIVE-LOAD] [DIAG-TRUTH-RECOVERY]
    async fn replay_workspace(
        &self,
        connection: &mut Option<FramedTransport>,
        payload: Vec<u8>,
    ) -> Result<()> {
        let target = rmp_serde::from_slice::<String>(&payload).ok();
        let reopened = match self
            .exchange(
                connection,
                "workspace/open",
                payload,
                request_budget("workspace/open"),
            )
            .await
        {
            Ok(_) => self.replay_overlays(connection, false).await,
            Err(error) => Err(error),
        };
        if let Some(target) = target.as_deref() {
            crate::load_progress::finished(self, target, reopened.is_ok());
        }
        reopened
    }

    /// Whether the remembered workspace `payload` can still open. One deleted
    /// since, such as a scratch solution a scaffold removed, never can, and each
    /// failed restore respawned the compiler again; it is skipped while it is
    /// missing and restored again once it is back. [DIAG-TRUTH-RECOVERY]
    fn still_opens(&self, payload: &[u8]) -> bool {
        match rmp_serde::from_slice::<String>(payload) {
            Ok(target) if !paths::exists(&target) => {
                warn!(sidecar = %self.name, "Remembered workspace no longer exists; restoring without it");
                false
            }
            _ => true,
        }
    }

    /// Replay ephemeral snapshots without holding VFS entries across awaits.
    async fn replay_overlays(
        &self,
        connection: &mut Option<FramedTransport>,
        selected: bool,
    ) -> Result<()> {
        let Some(documents) = self.session.documents.get().and_then(Weak::upgrade) else {
            return Ok(());
        };
        let scope = if selected {
            Some(self.workspace_overlay_scope(connection).await?)
        } else {
            None
        };
        let overlays = self.replayed_overlays(&documents, scope.as_ref());
        debug!(sidecar = %self.name, documents = overlays.len(), "Replaying compiler overlays");
        for overlay in &overlays {
            self.replay_overlay(connection, "textDocument/didChange", overlay)
                .await?;
        }
        if let Ok(mut pending) = self.session.pending_editor_paths.lock() {
            pending.retain(|path| {
                !overlays
                    .iter()
                    .any(|replayed| paths::native_paths_equal(path, &replayed.file_path))
            });
        }
        Ok(())
    }

    /// The buffers the workspace lists, or every one when nothing was selected;
    /// a project-less selection adds each buffer no project owns.
    fn replayed_overlays(
        &self,
        vfs: &Vfs,
        scope: Option<&HashSet<String>>,
    ) -> Vec<SidecarDidChangeReq> {
        let Some(listed) = scope.filter(|listed| self.projectless(listed)) else {
            return self.overlay_snapshot(vfs, scope);
        };
        self.overlay_snapshot(vfs, None)
            .into_iter()
            .filter(|overlay| {
                listed.contains(&paths::comparison_key(&overlay.file_path))
                    || unowned(&overlay.file_path)
            })
            .collect()
    }

    /// Offer one buffer. One the compiler refuses, such as a buffer in a folder
    /// deleted since it was opened, stays outside the compiler as it was before
    /// the respawn; failing the restore over it respawned the compiler and
    /// replayed the same buffer without end. Only a compiler that stops
    /// answering fails the restore. [DIAG-TRUTH-RECOVERY]
    async fn replay_overlay(
        &self,
        connection: &mut Option<FramedTransport>,
        method: &str,
        overlay: &SidecarDidChangeReq,
    ) -> Result<()> {
        let payload = rmp_serde::to_vec(overlay)?;
        match self
            .exchange(connection, method, payload, request_budget(method))
            .await
        {
            Err(error) if error.is::<CompilerRefusal>() => {
                warn!(sidecar = %self.name, %error, "Restored compiler refused a buffer; it stays outside the compiler");
                Ok(())
            }
            replayed => replayed.map(drop),
        }
    }

    /// Whether the selected workspace has no project: a folder that lists
    /// nothing, or a file-based app or script. Each open buffer no project owns
    /// loads there as its own app, so it is replayed beside what the workspace
    /// lists; a solution or project keeps only its own (GitHub #673).
    fn projectless(&self, listed: &HashSet<String>) -> bool {
        let target = self
            .session
            .snapshot()
            .ok()
            .and_then(|inputs| inputs.workspace)
            .and_then(|payload| rmp_serde::from_slice::<String>(&payload).ok());
        match target {
            Some(target) if !paths::is_directory(&target) => !matches!(
                paths::extension_key(&target).as_deref(),
                Some("SLN" | "SLNX" | "CSPROJ" | "FSPROJ")
            ),
            _ => listed.is_empty(),
        }
    }

    /// Enumerate the selected graph without compiling or adopting excluded open owners.
    async fn workspace_overlay_scope(
        &self,
        connection: &mut Option<FramedTransport>,
    ) -> Result<HashSet<String>> {
        let method = "workspace/diagnostics/documents";
        let payload = self
            .exchange(
                connection,
                method,
                rmp_serde::to_vec(&())?,
                request_budget(method),
            )
            .await?;
        let documents: Vec<DiagnosticDocument> =
            rmp_serde::from_slice(&payload).context("decode workspace overlay scope")?;
        Ok(documents
            .into_iter()
            .map(|document| paths::comparison_key(&document.file_path))
            .collect())
    }

    /// Clone only open inputs owned by this language engine for this replay.
    pub(crate) fn overlay_snapshot(
        &self,
        vfs: &Vfs,
        scope: Option<&HashSet<String>>,
    ) -> Vec<SidecarDidChangeReq> {
        vfs.iter()
            .filter(|document| self.owns_document(document.key()))
            .filter_map(
                |document| match crate::paths::uri_to_path(document.key().as_str()) {
                    Ok(file_path) => Some(SidecarDidChangeReq {
                        file_path,
                        new_text: document.content.clone(),
                    }),
                    Err(error) => {
                        warn!(uri = document.key().as_str(), %error, "Unsupported compiler overlay URI");
                        None
                    }
                },
            )
            .filter(|overlay| {
                scope.is_none_or(|paths| paths.contains(&paths::comparison_key(&overlay.file_path)))
            })
            .collect()
    }

    /// Projected Razor buffers use Roslyn; F# buffers use FCS.
    fn owns_document(&self, uri: &lsp_types::Uri) -> bool {
        matches!(
            (self.language, LangId::from_uri(uri)),
            (Some(LangId::FSharp), Some(LangId::FSharp))
                | (
                    Some(LangId::CSharp),
                    Some(LangId::CSharp | LangId::Razor | LangId::Template),
                )
        )
    }
}

/// A buffer no project owns — a file-based app, a script, a loose F# source —
/// is never listed by a project-less workspace before it loads, yet opening
/// that workspace reset the compiler: it is replayed, or a folder with no
/// project never loads the apps it holds (GitHub #673). Classified as its
/// `didOpen` was. Implements [SCRIPT-DEGRADE] and [SCRIPT-ROUTE-LAZY].
fn unowned(file_path: &str) -> bool {
    matches!(
        DocumentKind::of(std::path::Path::new(file_path), None),
        DocumentKind::CSharpFileBasedApp
            | DocumentKind::CSharpScript
            | DocumentKind::FSharpScript
            | DocumentKind::FSharpLooseSource
    )
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
