//! Sync closed-source disk edits before refreshing compiler truth. [DIAG-LSP-REFRESH]

use std::collections::HashSet;
use std::sync::Arc;

use anyhow::Result;
use lsp_server::Message;
use lsp_types::{DidChangeWatchedFilesParams, FileChangeType, FileEvent, Uri};
use tokio::sync::mpsc;

use crate::host_state::Host;
use crate::paths;
use crate::sidecar::manager::SidecarManager;

/// One native watched-file batch owed a serialized reload pass. A storm of
/// editor/test fixture writes becomes a burst of these; the worker collapses
/// them so the foreground loop never waits behind a full project-graph reload.
pub(super) struct ReloadBatch {
    /// Native observation loss (`sharplspRescan`) reloads compilers whose inputs changed.
    rescan: bool,
    /// Touched paths owed a reload check and closed-file disk sync.
    changes: Vec<FileEvent>,
    /// Non-restore inputs still require the normal stale-assets gate.
    restore: bool,
}

/// Background owner of watched-file reloads. The foreground loop only enqueues;
/// the worker applies each coalesced batch one at a time on the runtime, so a
/// reload can never stall `sharplsp/configuration`, `sharplsp/hotReload`, test
/// discovery or navigation ([DIAG-LSP-REFRESH], [DIAG-ANALYSIS-CANCELLATION]).
pub(super) struct ReloadWorker {
    /// Non-blocking queue from the foreground loop to the serialized worker.
    enqueue: mpsc::UnboundedSender<ReloadBatch>,
}

/// Apply watched source changes without clobbering unsaved editor overlays.
pub fn watched(
    host: &Host,
    params: serde_json::Value,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    sender: &crossbeam_channel::Sender<Message>,
) -> Result<()> {
    let rescan = needs_rescan(&params);
    let params: DidChangeWatchedFilesParams = serde_json::from_value(params)?;
    for change in &params.changes {
        tracing::debug!(uri = change.uri.as_str(), typ = ?change.typ, "Watched diagnostic input");
    }
    // Supersede pending diagnostic work before the reload is forwarded
    // ([DIAG-LSP-REFRESH]), then hand the reload itself to the background
    // worker so request handling is never blocked by a compiler-workspace load.
    // A removed path that is no input (a vanished folder, or an editor's temp
    // file) or a pure rescan supersedes nothing until the worker finds it
    // concerns a compiler (#694).
    if !params.changes.iter().all(removed_non_input) {
        super::state::invalidate(host)?;
    }
    if !rescan && params.changes.is_empty() {
        return Ok(());
    }
    let batch = ReloadBatch {
        restore: restore_required(rescan, &params.changes)?,
        rescan,
        changes: params.changes,
    };
    host.pull
        .reloads
        .update(|worker| {
            worker
                .get_or_insert_with(|| reload_worker(host, runtime, sidecars, sender))
                .enqueue
                .send(batch)
        })
        .map_err(|_stopped| anyhow::anyhow!("watched-file reload worker stopped"))?;
    Ok(())
}

/// Start the connection's serialized reload worker on its sidecars and sender.
fn reload_worker(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    sender: &crossbeam_channel::Sender<Message>,
) -> ReloadWorker {
    let (enqueue, batches) = mpsc::unbounded_channel();
    let sidecars = sidecars.map(|sidecar| sidecar.map(Arc::clone));
    let (host, sender) = (host.clone(), sender.clone());
    drop(runtime.spawn(reload_loop(host, batches, sidecars, sender)));
    ReloadWorker { enqueue }
}

/// Serialize reload passes and coalesce batches that arrive while one runs.
async fn reload_loop(
    host: Host,
    mut batches: mpsc::UnboundedReceiver<ReloadBatch>,
    sidecars: [Option<Arc<SidecarManager>>; 2],
    sender: crossbeam_channel::Sender<Message>,
) {
    while let Some(first) = batches.recv().await {
        let mut current = first;
        loop {
            // Collapse every batch queued so far into one reload pass.
            while let Ok(next) = batches.try_recv() {
                current.rescan |= next.rescan;
                current.restore |= next.restore;
                current.changes.extend(next.changes);
            }
            let sidecar_refs = sidecars.each_ref().map(|sidecar| sidecar.as_ref());
            if let Err(error) = apply_batch(&host, &current, sidecar_refs, &sender).await {
                tracing::warn!(%error, "Watched-file reload failed");
            }
            // A batch that landed while the reload ran owes one further pass.
            match batches.try_recv() {
                Ok(next) => current = next,
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return,
            }
        }
    }
}

/// One reload pass: reload the compilers whose graph the batch concerns and sync
/// closed-file disk text,
/// then retire the identities pulls minted while the compiler held the old
/// inputs. A pull can reach the compiler between the watched event and this
/// mutation and memoize pre-change text. [DIAG-LSP-REFRESH] [DIAG-TRUTH-GUARANTEES]
async fn apply_batch(
    host: &Host,
    batch: &ReloadBatch,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    sender: &crossbeam_channel::Sender<Message>,
) -> Result<()> {
    tracing::debug!(
        count = batch.changes.len(),
        rescan = batch.rescan,
        "Diagnostic inputs changed"
    );
    let concerned =
        super::relevance::concerned(batch.rescan, &batch.changes, sidecars, &host.vfs).await?;
    let reloaded = concerned.contains(&true);
    if reloaded {
        if batch.rescan {
            super::state::supersede_all(host);
            super::state::invalidate(host)?;
        }
        reload(sidecars, concerned, batch.restore).await?;
    }
    let synced = sync_closed_sources(host, &batch.changes, sidecars).await?;
    // Removed paths that are no inputs and concern no compiler (an editor's
    // temp file, a lock file) change nothing a client was shown.
    if !reloaded && !synced && batch.changes.iter().all(removed_non_input) {
        return Ok(());
    }
    republish_solution(host, sidecars, sender);
    if reloaded || synced {
        super::state::invalidate(host)?;
    }
    Ok(())
}

/// Hand the compiler the disk text of every touched source no editor holds
/// open; whether any was handed over.
async fn sync_closed_sources(
    host: &Host,
    changes: &[FileEvent],
    sidecars: [Option<&Arc<SidecarManager>>; 2],
) -> Result<bool> {
    let mut synced = false;
    for change in changes
        .iter()
        .filter(|change| change.typ != FileChangeType::DELETED)
    {
        let path = paths::uri_to_path(change.uri.as_str())?;
        if host.vfs.get_content_for_path_canonical(&path).is_none()
            && paths::is_diagnostic_source(&path)
        {
            update_source(host, &change.uri, &path, sidecars).await?;
            synced = true;
        }
    }
    Ok(synced)
}

/// Push clients receive the solution-wide republish a pull refresh stands in for.
fn republish_solution(
    host: &Host,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    sender: &crossbeam_channel::Sender<Message>,
) {
    let config = super::state::configuration(host);
    if super::state::is_pull(host) || !config.solution_wide_analysis {
        return;
    }
    for sidecar in sidecars.into_iter().flatten() {
        crate::diagnostics::request_solution_in_background(
            Arc::clone(sidecar),
            sender.clone(),
            config.project_filter.clone(),
        );
    }
}

/// A removal of a path that is no compiler input itself. (#637)
fn removed_non_input(change: &FileEvent) -> bool {
    change.typ == FileChangeType::DELETED
        && paths::uri_to_path(change.uri.as_str())
            .is_ok_and(|path| !paths::is_diagnostic_input(path))
}

/// Build output is consumed by this reload; only other inputs can request
/// another restore. A restore after outputs were rewritten or removed rewrites
/// them again and feeds the next batch. [DIAG-RESTORE] [DIAG-LSP-REFRESH]
fn restore_required(rescan: bool, changes: &[FileEvent]) -> Result<bool> {
    changes.iter().try_fold(rescan, |required, change| {
        let path = paths::uri_to_path(change.uri.as_str())?;
        Ok(required || !paths::is_build_output(path))
    })
}

/// Native input loss has no complete URI list; this internal marker requests full reload.
pub fn needs_rescan(params: &serde_json::Value) -> bool {
    params
        .get("sharplspRescan")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

/// Reload the compilers a batch concerns: each reopens independently so one
/// compiler's failure (e.g. ambiguous solutions) never aborts the other (#713).
async fn reload(
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    concerned: [bool; 2],
    restore: bool,
) -> Result<()> {
    let mut first_error = None;
    for (sidecar, concerned) in sidecars.into_iter().zip(concerned) {
        if let Some(sidecar) = sidecar.filter(|_| concerned)
            && let Err(error) = reopen(sidecar, restore).await
        {
            tracing::warn!(sidecar = %sidecar.name(), %error, "Compiler reload failed");
            let _ = first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Reopen a compiler's workspace under the lock every open holds, so no
/// solution switch slips between the graph captured here and the reopen. The
/// open replays the new graph's buffers; the buffers the previous graph owned
/// replay after it, so an owner adopted for an open file survives the reload
/// and a document an explicit selection excluded is never handed back to owner
/// adoption. [DIAG-TRUTH-RECOVERY] [DIAG-LSP-REFRESH]
async fn reopen(sidecar: &SidecarManager, restore: bool) -> Result<()> {
    let mut opened = sidecar.lock_workspace().await;
    let Some(target) = opened.target.clone() else {
        return Ok(());
    };
    sidecar.load_for(0);
    let owned = graph(sidecar).await?;
    let reopened = reopen_with_overlays(sidecar, &mut opened, &target, &owned, restore).await;
    // A watcher open also streams restoring/loaded project steps. Close them
    // after replay, while the workspace cannot be superseded. [PERF-PROGRESSIVE-LOAD]
    crate::load_progress::finished(sidecar, &target, reopened.is_ok());
    drop(opened);
    reopened
}

/// Load and replay while the caller owns the workspace.
async fn reopen_with_overlays(
    sidecar: &SidecarManager,
    opened: &mut crate::workspace_open::OpenedWorkspace,
    target: &str,
    owned: &HashSet<String>,
    restore: bool,
) -> Result<()> {
    crate::workspace_open::open_workspace_locked(sidecar, opened, target, restore).await?;
    for overlay in sidecar.overlay_snapshot(Some(owned)) {
        let payload = rmp_serde::to_vec(&overlay)?;
        let _response = sidecar
            .request_holding_workspace("textDocument/didChange", payload)
            .await?;
    }
    Ok(())
}

/// The comparison keys of every input the compiler's loaded graph holds.
async fn graph(sidecar: &SidecarManager) -> Result<HashSet<String>> {
    Ok(super::engine_documents_holding_workspace(sidecar)
        .await?
        .iter()
        .map(|document| paths::comparison_key(&document.file_path))
        .collect())
}

/// Complete the actual compiler mutation before dependent pulls are invalidated.
pub fn closed(
    host: &Host,
    uri: &Uri,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
) -> Result<()> {
    let path = paths::uri_to_path(uri.as_str())?;
    let [csharp, fsharp] = sidecars;
    let Some(compiler) = crate::diagnostic_publish::sidecar_for_uri(host, uri, csharp, fsharp)
    else {
        return Ok(());
    };
    let told = compiler.editor_update("textDocument/didClose", &path, || {
        Ok(crate::sidecar::manager::closed_text(&path)?)
    });
    runtime.block_on(told)
}

/// Complete the actual compiler mutation before dependent pulls are invalidated.
async fn update_source(
    host: &Host,
    uri: &Uri,
    path: &str,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
) -> Result<()> {
    let [csharp, fsharp] = sidecars;
    let sidecar = crate::diagnostic_publish::sidecar_for_uri(host, uri, csharp, fsharp);
    let Some(sidecar) = sidecar else {
        return Ok(());
    };
    let request = crate::semantic::SidecarDidChangeReq {
        file_path: path.to_owned(),
        new_text: std::fs::read_to_string(path)?,
    };
    let _response = sidecar
        .request("textDocument/didClose", rmp_serde::to_vec(&request)?)
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;
