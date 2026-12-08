//! `sharplsp/loadSolution` — reload both sidecars with an explicit solution file.
//!
//! The extension sends this when the user selects a solution. Without it, the
//! sidecar receives only the workspace root and picks an arbitrary solution
//! from recursive search, which breaks hover/definition/etc.

use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use lsp_server::{Connection, Message, Request};
use tracing::{error, info};

use crate::config::AnalyzersConfig;
use crate::sidecar::manager::{SidecarManager, WorkspaceOpenTicket};
use crate::vfs::Vfs;
use crate::{diagnostics, pull_diagnostics, workspace_open};

/// Live `[analyzers]` config applied whenever `sharplsp/loadSolution` opens a workspace.
static LIVE_ANALYZERS: RwLock<AnalyzersConfig> = RwLock::new(AnalyzersConfig {
    dead_code: true,
    monorepo: false,
});

/// Store the active `[analyzers]` config for explicit and picker-deferred solution opens.
pub(crate) fn configure_live_analyzers(analyzers: &AnalyzersConfig) {
    *LIVE_ANALYZERS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = analyzers.clone();
}

/// Read the active `[analyzers]` config for a solution open.
fn live_analyzers() -> AnalyzersConfig {
    LIVE_ANALYZERS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Handle `sharplsp/loadSolution`, opening the solution in every running sidecar.
pub(crate) fn handle(
    req: Request,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    connection: &Connection,
    vfs: &Arc<Vfs>,
) -> Result<serde_json::Value> {
    let params: serde_json::Value = serde_json::from_value(req.params)?;
    let sln_path = params
        .get("solutionPath")
        .and_then(|v| v.as_str())
        .context("sharplsp/loadSolution requires { solutionPath: string }")?;

    info!("Loading solution: {sln_path}");
    // Only the compilers whose language the solution holds start (#662); one
    // already holding a workspace reopens on the pick, so the previous
    // solution's documents leave it. Implements [SIDECAR-LANGUAGE-GATE].
    let (roslyn, fcs) =
        crate::workspace_targets::solution_languages(std::path::Path::new(sln_path), None);
    let [csharp, fsharp] = sidecars;
    let running: Vec<_> = [wanted(csharp, roslyn), wanted(fsharp, fcs)]
        .into_iter()
        .flatten()
        .collect();
    // Counted before selection supersedes anything, so no pull sees a gap.
    for _ in &running {
        pull_diagnostics::state::load_started();
    }
    let generation = match pull_diagnostics::state::select_workspace_with_generation(sln_path) {
        Ok(generation) => generation,
        Err(error) => {
            pull_diagnostics::state::load_aborted(running.len());
            return Err(error);
        }
    };

    for sidecar in running {
        let ticket = sidecar.begin_workspace_open(Some(generation));
        crate::explorer_cache::announce(sln_path);
        let sidecar = Arc::clone(sidecar);
        let target = sln_path.to_owned();
        let sender = connection.sender.clone();
        let vfs = Arc::clone(vfs);
        drop(runtime.spawn(async move {
            open_solution(sidecar, &target, generation, Some(ticket), sender, vfs).await;
        }));
    }
    Ok(serde_json::json!({ "success": true }))
}

/// A compiler opens the pick when the solution holds its language, or when it
/// already holds a workspace the pick replaces. [SIDECAR-LANGUAGE-GATE]
pub(crate) fn wanted(
    sidecar: Option<&Arc<SidecarManager>>,
    language: bool,
) -> Option<&Arc<SidecarManager>> {
    sidecar.filter(|sidecar| {
        language
            || sidecar.has_workspace()
            || (sidecar.workspace_open_requested() && !sidecar.workspace_open_finished())
    })
}

/// Open `target` in one sidecar, under the live diagnostic policy, then either
/// hand the pull store the loaded engine or start the push-model solution scan.
pub(crate) async fn open_solution(
    sidecar: Arc<SidecarManager>,
    target: &str,
    generation: u64,
    ticket: Option<WorkspaceOpenTicket>,
    sender: crossbeam_channel::Sender<Message>,
    vfs: Arc<Vfs>,
) {
    // The explorer's tree is read before the compiler takes the load. [PERF-PROGRESSIVE-LOAD]
    crate::explorer_cache::prefetch(&sidecar, target, &vfs).await;
    let opened =
        workspace_open::open_workspace_if_current(&sidecar, target, Some(generation)).await;
    drop(ticket);
    pull_diagnostics::state::load_finished().await;
    if matches!(opened, Ok(false)) || !pull_diagnostics::state::is_current_workspace(generation) {
        return;
    }
    sidecar.mark_workspace_open_finished();
    if let Err(err) = opened {
        error!("{} sidecar workspace/open failed: {err:#}", sidecar.name());
        return;
    }
    // Apply `[analyzers]` even when picker-deferred or superseding startup. [ANALYZERS-DEADCODE-SEVERITY]
    workspace_open::configure_analyzers(&sidecar, &live_analyzers()).await;
    // The open applied the live diagnostic policy before loading; the policy
    // captured at the pick is stale by now and never reapplied. [DIAG-RESTORE]
    info!("Solution loaded in {} sidecar", sidecar.name());
    // The selection may be this compiler's first open. [SCRIPT-ROUTE-HEALTH]
    drop(tokio::spawn(workspace_open::watch(Arc::clone(&sidecar))));
    if pull_diagnostics::state::is_pull() {
        pull_diagnostics::state::engine_loaded();
        return;
    }
    diagnostics::request_solution_in_background(sidecar, sender, vec![], vfs);
}
