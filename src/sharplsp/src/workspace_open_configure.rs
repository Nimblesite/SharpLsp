//! Sidecar configuration RPC pushes sent around `workspace/open`: diagnostics,
//! active document hint, live logging level, and analyzer flags.

use anyhow::Result;
use tracing::{debug, info, warn};

use crate::config::AnalyzersConfig;
use crate::sidecar::manager::SidecarManager;

/// Configure diagnostic analysis without changing compiler-error visibility.
pub(crate) async fn configure_diagnostics(
    sidecar: &SidecarManager,
    analyzers_enabled: bool,
    auto_restore_on_open: bool,
) -> Result<()> {
    // The fourth field is `server.debounce_ms`, the directive reload window
    // [SCRIPT-RELOAD]; the fifth is `fsharp.script_arguments` [SCRIPT-FSX-ARGUMENTS].
    let debounce_ms = sidecar.host().requests.debounce_ms.get();
    let scripts = sidecar.host().script_arguments.get();
    let fields = (
        analyzers_enabled,
        true,
        auto_restore_on_open,
        debounce_ms,
        scripts,
    );
    let payload = rmp_serde::to_vec(&fields)?;
    let _response = sidecar.request("diagnostics/configure", payload).await?;
    Ok(())
}

/// Inform a sidecar which document is active before `workspace/open` so it
/// restores and loads the owning project and its references first ([PERF-PROGRESSIVE-LOAD]).
pub(super) async fn configure_active_document(sidecar: &SidecarManager) {
    let Some(path) = sidecar.host().active_document.get() else {
        return;
    };
    if let Ok(payload) = rmp_serde::to_vec(&path)
        && let Err(err) = sidecar
            .request_holding_workspace("workspace/activeDocument", payload)
            .await
    {
        debug!(
            sidecar = sidecar.name(),
            %err,
            "workspace/activeDocument hint not accepted by sidecar"
        );
    }
}

/// Push a Serilog minimum level name to a running sidecar via `logging/configure`
/// so `[server] log_level` changes take effect live without restarting (#564).
/// [SIDECAR-OBSERVABILITY]
pub(crate) async fn configure_logging(sidecar: &SidecarManager, level: &str) {
    match rmp_serde::to_vec(&level) {
        Ok(payload) => match sidecar.request("logging/configure", payload).await {
            Ok(_) => info!(
                sidecar = sidecar.name(),
                level, "Logging level applied live to sidecar"
            ),
            Err(err) => warn!(
                sidecar = sidecar.name(),
                %err,
                "logging/configure failed for sidecar"
            ),
        },
        Err(err) => warn!("serialize logging/configure failed: {err:#}"),
    }
}

/// Push analyzer flags from `[analyzers]` in `sharplsp.toml` to a sidecar via
/// `analyzers/configure`. Sidecars that do not register the method ignore it; any
/// failure is logged and never aborts startup. The flags drive the monorepo
/// dead-code analyzer ([ANALYZERS-DEADCODE-SEVERITY]) in both the F# and C# sidecars.
pub(crate) async fn configure_analyzers(sidecar: &SidecarManager, analyzers: &AnalyzersConfig) {
    #[derive(serde::Serialize)]
    struct ConfigureRequest {
        dead_code: bool,
        monorepo: bool,
    }
    let req = ConfigureRequest {
        dead_code: analyzers.dead_code,
        monorepo: analyzers.monorepo,
    };
    match rmp_serde::to_vec(&req) {
        Ok(payload) => match sidecar.request("analyzers/configure", payload).await {
            Ok(_) => info!(
                "Analyzers configured for {} sidecar (dead_code={}, monorepo={})",
                sidecar.name(),
                analyzers.dead_code,
                analyzers.monorepo
            ),
            Err(err) => warn!(
                "analyzers/configure failed for {} sidecar: {err:#}",
                sidecar.name()
            ),
        },
        Err(err) => warn!("serialize analyzers/configure failed: {err:#}"),
    }
}
