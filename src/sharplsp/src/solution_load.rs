//! `sharplsp/loadSolution` — reload both sidecars with an explicit solution file.
//!
//! The extension sends this when the user selects a solution. Without it, the
//! sidecar receives only the workspace root and picks an arbitrary solution
//! from recursive search, which breaks hover/definition/etc.

use std::sync::Arc;

use anyhow::{Context, Result};
use lsp_server::{Connection, Message, Request};
use tracing::{error, info};

use crate::host_state::Host;
use crate::sidecar::manager::{SidecarManager, WorkspaceOpenTicket};
use crate::{diagnostics, pull_diagnostics, workspace_open};

/// Handle `sharplsp/loadSolution`, opening the solution in every running sidecar.
pub(crate) fn handle(
    host: &Host,
    req: Request,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    connection: &Connection,
) -> Result<serde_json::Value> {
    let params: serde_json::Value = serde_json::from_value(req.params)?;
    let sln_path = params
        .get("solutionPath")
        .and_then(|v| v.as_str())
        .context("sharplsp/loadSolution requires { solutionPath: string }")?;
    // The editor's selection generation tags this open's progress. [PERF-PROGRESSIVE-LOAD]
    let load_id = params
        .get("loadId")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_default();

    info!("Loading solution: {sln_path}");
    // Only the compilers whose language the solution holds start (#662); one
    // already holding a workspace reopens on the pick, so the previous
    // solution's documents leave it. Implements [SIDECAR-LANGUAGE-GATE].
    let (roslyn, fcs) = crate::workspace_targets::solution_languages(
        std::path::Path::new(sln_path),
        None,
        &host.templates,
    );
    let [csharp, fsharp] = sidecars;
    let running: Vec<_> = [wanted(csharp, roslyn), wanted(fsharp, fcs)]
        .into_iter()
        .flatten()
        .collect();
    // Counted before selection supersedes anything, so no pull sees a gap.
    for _ in &running {
        pull_diagnostics::state::load_started(host);
    }
    let generation = match pull_diagnostics::state::select_workspace_with_generation(host, sln_path)
    {
        Ok(generation) => generation,
        Err(error) => {
            pull_diagnostics::state::load_aborted(host, running.len());
            return Err(error);
        }
    };

    let languages: Vec<&'static str> = running
        .iter()
        .map(|sidecar| crate::load_progress::language_name(sidecar))
        .collect();
    for sidecar in running {
        let ticket = sidecar.begin_workspace_open(Some(generation));
        crate::explorer_cache::announce(host, sln_path);
        let sidecar = Arc::clone(sidecar);
        let target = sln_path.to_owned();
        let sender = connection.sender.clone();
        let pick = Pick {
            generation,
            load_id,
        };
        drop(runtime.spawn(async move {
            open_solution(sidecar, &target, pick, Some(ticket), sender).await;
        }));
    }
    Ok(serde_json::json!({ "success": true, "languages": languages }))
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

/// The selection one open serves.
#[derive(Clone, Copy)]
pub(crate) struct Pick {
    /// The host's generation of the selected workspace.
    pub(crate) generation: u64,
    /// The editor request that picked it; zero is none.
    pub(crate) load_id: u64,
}

/// Open `target` in one sidecar, under the live diagnostic policy, then either
/// hand the pull store the loaded engine or start the push-model solution scan.
pub(crate) async fn open_solution(
    sidecar: Arc<SidecarManager>,
    target: &str,
    pick: Pick,
    ticket: Option<WorkspaceOpenTicket>,
    sender: crossbeam_channel::Sender<Message>,
) {
    // The explorer's tree is read before the compiler takes the load. [PERF-PROGRESSIVE-LOAD]
    crate::explorer_cache::prefetch(&sidecar, target).await;
    let host = sidecar.host().clone();
    let opened = workspace_open::open_workspace_if_current(
        &sidecar,
        target,
        Some(pick.generation),
        pick.load_id,
    )
    .await;
    drop(ticket);
    pull_diagnostics::state::load_finished(&host).await;
    if matches!(opened, Ok(false))
        || !pull_diagnostics::state::is_current_workspace(&host, pick.generation)
    {
        return;
    }
    sidecar.mark_workspace_open_finished();
    if let Err(err) = opened {
        error!("{} sidecar workspace/open failed: {err:#}", sidecar.name());
        return;
    }
    // Apply `[analyzers]` even when picker-deferred or superseding startup. [ANALYZERS-DEADCODE-SEVERITY]
    workspace_open::configure_analyzers(&sidecar, &host.analyzers.get()).await;
    // The open applied the live diagnostic policy before loading; the policy
    // captured at the pick is stale by now and never reapplied. [DIAG-RESTORE]
    info!("Solution loaded in {} sidecar", sidecar.name());
    // The selection may be this compiler's first open. [SCRIPT-ROUTE-HEALTH]
    drop(tokio::spawn(workspace_open::watch(Arc::clone(&sidecar))));
    if pull_diagnostics::state::is_pull(&host) {
        pull_diagnostics::state::engine_loaded(&host);
        return;
    }
    diagnostics::request_solution_in_background(sidecar, sender, vec![]);
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use lsp_server::{Connection, Request, RequestId};
    use serde_json::json;

    use super::handle;
    use crate::config::DiagnosticsConfig;
    use crate::host_state::Host;
    use crate::pull_diagnostics::state;
    use crate::sidecar::fake_compiler::{Fake, answering, empty};
    use crate::tree_sitter_parse::LangId;

    fn mixed_solution(dir: &tempfile::TempDir) -> Result<String> {
        let slnx = dir.path().join("Mixed.slnx");
        let xml = concat!(
            "<Solution>",
            "<Project Path=\"App/App.csproj\" />",
            "<Project Path=\"Lib/Lib.fsproj\" />",
            "</Solution>"
        );
        std::fs::write(&slnx, xml)?;
        Ok(slnx.to_string_lossy().into_owned())
    }

    fn load_request(id: i32, sln_path: &str) -> Request {
        Request {
            id: RequestId::from(id),
            method: "sharplsp/loadSolution".to_owned(),
            params: json!({ "solutionPath": sln_path }),
        }
    }

    /// `sharplsp/loadSolution` reports the exact language sidecars it started so
    /// the editor never waits forever on a disabled compiler ([PERF-PROGRESSIVE-LOAD]).
    #[test]
    fn load_solution_reports_only_enabled_started_languages() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tempfile::tempdir()?;
        let sln = mixed_solution(&dir)?;
        let csharp = Fake::connect_as(host, &runtime, LangId::CSharp, answering(empty()));
        let fsharp = Fake::connect_as(host, &runtime, LangId::FSharp, answering(empty()));
        let (connection, _peer) = Connection::memory();
        state::shutdown(host);
        let capabilities: lsp_types::ClientCapabilities =
            serde_json::from_value(json!({"textDocument":{"diagnostic":{}}}))?;
        state::initialize(
            host,
            &capabilities,
            &DiagnosticsConfig::default(),
            &runtime,
            [None, None],
            connection.sender.clone(),
        )?;

        let cs_only = handle(
            host,
            load_request(1, &sln),
            &runtime,
            [Some(&csharp.manager), None],
            &connection,
        )?;
        anyhow::ensure!(cs_only["success"] == json!(true), "expected success=true");
        anyhow::ensure!(
            cs_only["languages"] == json!(["csharp"]),
            "expected [\"csharp\"], got {}",
            cs_only["languages"]
        );

        let fs_only = handle(
            host,
            load_request(2, &sln),
            &runtime,
            [None, Some(&fsharp.manager)],
            &connection,
        )?;
        anyhow::ensure!(
            fs_only["languages"] == json!(["fsharp"]),
            "expected [\"fsharp\"], got {}",
            fs_only["languages"]
        );

        let none = handle(
            host,
            load_request(3, &sln),
            &runtime,
            [None, None],
            &connection,
        )?;
        anyhow::ensure!(
            none["languages"] == json!([]),
            "expected [], got {}",
            none["languages"]
        );

        let both = handle(
            host,
            load_request(4, &sln),
            &runtime,
            [Some(&csharp.manager), Some(&fsharp.manager)],
            &connection,
        )?;
        anyhow::ensure!(
            both["languages"] == json!(["csharp", "fsharp"]),
            "expected [\"csharp\", \"fsharp\"], got {}",
            both["languages"]
        );
        state::shutdown(host);
        Ok(())
    }
}
