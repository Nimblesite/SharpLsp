//! LSP 3.17 document/workspace pulls. Implements [DIAG-LSP-PULL].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context, Result};
use lsp_server::Request;
use lsp_types::{DocumentDiagnosticParams, WorkspaceDiagnosticParams};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::host_state::Host;
use crate::paths;
use crate::sidecar::manager::SidecarManager;

pub(crate) mod changes;
pub(crate) mod events;
pub(crate) mod monitor;
mod opened_inputs;
mod relevance;
pub(crate) mod requests;
pub(crate) mod state;

pub(crate) use opened_inputs::{OpenedInputs, read_inputs};

/// Source metadata; enumeration never eagerly compiles the solution.
#[derive(Deserialize)]
pub(crate) struct DiagnosticDocument {
    /// Native source path owned by the engine.
    pub(crate) file_path: String,
    /// Owning project name used by the scope filter.
    project_name: String,
    /// Owning native project path used by the scope filter.
    project_path: String,
}

/// Return full truth or an unchanged identity; failures remain request errors.
fn handle_document_diagnostic(
    host: &Host,
    req: Request,
    snapshot: &requests::Snapshot,
) -> Result<Value> {
    let params: DocumentDiagnosticParams = serde_json::from_value(req.params)?;
    document_report(
        host,
        params.text_document.uri.as_str(),
        params.previous_result_id.as_deref(),
        host.vfs.get_version_canonical(&params.text_document.uri),
        snapshot,
    )
}

/// Pull both engines, including unopened sources, and retire removed results.
fn handle_workspace_diagnostic(
    host: &Host,
    req: Request,
    runtime: &tokio::runtime::Handle,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    snapshot: &requests::Snapshot,
) -> Result<Value> {
    let params: WorkspaceDiagnosticParams = serde_json::from_value(req.params)?;
    let config = state::configuration(host);
    let documents = if config.solution_wide_analysis {
        let documents = runtime.block_on(documents(sidecars))?;
        snapshot.check()?;
        if let Some(revision) = snapshot.revision {
            state::watch_documents(host, &documents, revision)?;
        }
        documents
    } else {
        Vec::new()
    };
    let filter = paths::project_glob_filter(&config.project_filter)?;
    let items = collect_reports(host, documents, filter.as_ref(), &params, snapshot)?;
    Ok(json!({ "items": items }))
}

/// Stream when requested; otherwise return one ordered, complete workspace report.
fn collect_reports(
    host: &Host,
    documents: Vec<DiagnosticDocument>,
    filter: Option<&globset::GlobSet>,
    params: &WorkspaceDiagnosticParams,
    snapshot: &requests::Snapshot,
) -> Result<Vec<Value>> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let workspace = state::workspace(host)?;
    let previous = PreviousIds::new(params);
    for document in documents
        .into_iter()
        .filter(|document| project_matches(document, filter, workspace.as_deref()))
    {
        snapshot.check()?;
        let uri = paths::path_to_lsp_uri(&document.file_path)?;
        if seen.insert(paths::comparison_key(&document.file_path)) {
            let prior = previous.get(uri.as_str());
            let Some(report) =
                unrefused(host, workspace_report(host, uri.as_str(), prior, snapshot))?
            else {
                continue;
            };
            if is_new_clean_project(&document.file_path, prior, &report) {
                continue;
            }
            if let Some(token) = &params.partial_result_params.partial_result_token {
                snapshot.partial(token, &report)?;
            } else {
                items.push(report);
            }
        }
    }
    snapshot.check()?;
    retire_previous(params, &seen, &mut items, snapshot)?;
    Ok(items)
}

/// A document the compiler refuses is left as the editor last had it, counted as
/// seen so it is never retired as clean, while the other documents report. A
/// refusal failed the whole pull before, which the editor asked again at once
/// (#527). [DIAG-TRUTH-GUARANTEES]
fn unrefused(host: &Host, report: Result<Value>) -> Result<Option<Value>> {
    match report {
        Err(error) if requests::settled_refusal(host, &error) => {
            tracing::debug!(%error, "Workspace pull left a refused document as it was");
            Ok(None)
        }
        report => report.map(Some),
    }
}

/// Document-level report shared by individual and workspace pulls.
fn document_report(
    host: &Host,
    uri: &str,
    previous: Option<&str>,
    version: Option<i32>,
    snapshot: &requests::Snapshot,
) -> Result<Value> {
    snapshot.check()?;
    let version = version.unwrap_or_default();
    let result_id = snapshot.store.result_id(version);
    if previous == Some(result_id.as_str()) {
        return Ok(json!({ "kind": "unchanged", "resultId": result_id }));
    }
    let report = snapshot
        .store
        .diagnostics_cancellable(uri, version, snapshot.cancellation())?;
    if crate::diagnostics::has_restore_pending(report.items.as_ref()) {
        state::invalidate(host)?;
    }
    snapshot.check()?;
    Ok(json!({ "kind": "full", "resultId": report.result_id, "items": report.items.as_ref() }))
}

/// Add workspace URI/version fields to a per-document report.
fn workspace_report(
    host: &Host,
    uri: &str,
    previous: Option<&str>,
    snapshot: &requests::Snapshot,
) -> Result<Value> {
    let version = uri
        .parse()
        .ok()
        .and_then(|uri| host.vfs.get_version_canonical(&uri));
    let mut report = document_report(host, uri, previous, version, snapshot)?;
    let fields = report
        .as_object_mut()
        .context("diagnostic report must be an object")?;
    drop(fields.insert("uri".to_owned(), json!(uri)));
    drop(fields.insert("version".to_owned(), json!(version)));
    Ok(report)
}

/// The editor's previous result ids keyed once per pull by [`paths::uri_key`], the
/// first id winning: one lookup per document, where a scan that parsed both URIs of
/// every pair kept an idle host busy in large solutions.
struct PreviousIds<'a>(HashMap<String, &'a str>);

impl<'a> PreviousIds<'a> {
    /// Key every previous id of this pull.
    fn new(params: &'a WorkspaceDiagnosticParams) -> Self {
        Self(
            params
                .previous_result_ids
                .iter()
                .rev()
                .map(|previous| {
                    (
                        paths::uri_key(previous.uri.as_str()),
                        previous.value.as_str(),
                    )
                })
                .collect(),
        )
    }

    /// The previous id the editor holds for `uri`, however it spells the path.
    fn get(&self, uri: &str) -> Option<&'a str> {
        self.0.get(&paths::uri_key(uri)).copied()
    }
}

/// New clean projects need no editor entry; previous project errors must still be retired.
fn is_new_clean_project(path: &str, previous: Option<&str>, report: &Value) -> bool {
    paths::has_extension(path, &["csproj", "fsproj"])
        && previous.is_none()
        && report
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
}

/// Explicit empty reports retire diagnostics that left the active scope.
fn retire_previous(
    params: &WorkspaceDiagnosticParams,
    seen: &HashSet<String>,
    items: &mut Vec<Value>,
    snapshot: &requests::Snapshot,
) -> Result<()> {
    for previous in &params.previous_result_ids {
        let path = paths::uri_to_path(previous.uri.as_str())?;
        if !seen.contains(&paths::comparison_key(&path)) {
            items.push(
                json!({ "uri": previous.uri.as_str(), "version": null, "kind": "full",
                "resultId": snapshot.store.result_id(0), "items": [] }),
            );
        }
    }
    Ok(())
}

/// Metadata only, without the old eager get-all or simulated verification pass.
async fn documents(sidecars: [Option<&Arc<SidecarManager>>; 2]) -> Result<Vec<DiagnosticDocument>> {
    let mut documents = Vec::new();
    for sidecar in sidecars.into_iter().flatten() {
        documents.extend(engine_documents(sidecar).await?);
    }
    Ok(documents)
}

/// Source and project metadata define input scope independently of rendered diagnostics.
fn document_roots(documents: &[DiagnosticDocument]) -> Vec<std::path::PathBuf> {
    paths::diagnostic_watch_roots(
        documents
            .iter()
            .flat_map(|document| [document.file_path.as_str(), document.project_path.as_str()]),
    )
}

/// Preserve the source-only metadata RPC and enumerate project identities separately.
///
/// A compiler nothing opened has no documents and is not started to say so:
/// every caller (pulls, change relevance, reopen, the push fallback) asked an
/// unopened compiler and spawned it in a workspace without its language
/// ([SCRIPT-ROUTE-LAZY], #554, #662). Implements [SIDECAR-LANGUAGE-GATE].
async fn engine_documents(sidecar: &SidecarManager) -> Result<Vec<DiagnosticDocument>> {
    engine_documents_inner(sidecar, false).await
}

/// Enumerate diagnostic metadata while the caller already holds `lock_workspace()`.
async fn engine_documents_holding_workspace(
    sidecar: &SidecarManager,
) -> Result<Vec<DiagnosticDocument>> {
    engine_documents_inner(sidecar, true).await
}

/// Shared diagnostic metadata enumerator; callers holding `lock_workspace()` bypass the open gate.
async fn engine_documents_inner(
    sidecar: &SidecarManager,
    holding_workspace: bool,
) -> Result<Vec<DiagnosticDocument>> {
    let mut documents = Vec::new();
    if !sidecar.has_workspace() {
        return Ok(documents);
    }
    for method in [
        "workspace/diagnostics/documents",
        "workspace/diagnostics/projects",
    ] {
        let body = rmp_serde::to_vec(&())?;
        let payload = if holding_workspace {
            sidecar.request_holding_workspace(method, body).await?
        } else {
            sidecar.request(method, body).await?
        };
        documents.extend(
            rmp_serde::from_slice::<Vec<DiagnosticDocument>>(&payload)
                .context("decode diagnostic metadata")?,
        );
    }
    Ok(documents)
}

/// Reuse metadata-only enumeration for editors that take pushed diagnostics.
pub async fn paths_for_sidecar(
    sidecar: &SidecarManager,
    patterns: &[String],
) -> Result<Vec<String>> {
    let host = sidecar.host();
    let documents = engine_documents(sidecar).await?;
    let filter = paths::project_glob_filter(patterns)?;
    let workspace = state::workspace(host)?;
    Ok(documents
        .into_iter()
        .filter(|document| project_matches(document, filter.as_ref(), workspace.as_deref()))
        .map(|document| document.file_path)
        .collect())
}

/// Workspace-only project filtering leaves individual document pulls intact.
fn project_matches(
    document: &DiagnosticDocument,
    filter: Option<&globset::GlobSet>,
    workspace: Option<&str>,
) -> bool {
    filter.is_none_or(|filter| {
        paths::project_matches_globs(
            filter,
            &document.project_name,
            &document.project_path,
            workspace,
        )
    })
}
