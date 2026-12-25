//! Live settings reach each compiler from its own task, one at a time per
//! compiler: a compiler busy with a request or a solution load never holds the
//! caller, which for a settings change is the input loop (#237, #723). Each
//! push reads the host's value once it holds the compiler's turnstile, so the
//! last push a compiler hears always carries the latest value.
//! [DIAG-CONFIG] [SHARPLSP-ARCHITECTURE-ROUTING] [SIDECAR-OBSERVABILITY]

use std::sync::Arc;

use anyhow::Result;
use lspkit_server::pull::PullStore;
use tracing::warn;

use crate::config::DiagnosticsConfig;
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::workspace_open;

/// A live setting the compilers are told.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Setting {
    /// The `[analyzers]` policy: reports are analyzed again once it is applied.
    Analyzers,
    /// The minimum log level.
    Logging,
}

/// Each compiler with the turnstile its pushes pass, and where they run.
type Turns = (
    Vec<(Arc<SidecarManager>, Arc<tokio::sync::Mutex<()>>)>,
    tokio::runtime::Handle,
);

/// The session's compilers and their turnstiles.
fn turns(host: &Host) -> Result<Turns> {
    super::with_session(host, |session| {
        let engines = session.engines.iter().cloned();
        let turns = engines.zip(session.pushes.iter().cloned()).collect();
        Ok((turns, session.runtime.clone()))
    })
}

/// Tell every compiler the host's live `setting`, without waiting for any.
pub(crate) fn push(host: &Host, setting: Setting) -> Result<()> {
    let (turns, runtime) = turns(host)?;
    for (engine, turn) in turns {
        drop(runtime.spawn(push_setting(engine, turn, setting)));
    }
    Ok(())
}

/// Send `engine` the live `setting` once its previous push is done.
async fn push_setting(
    engine: Arc<SidecarManager>,
    turn: Arc<tokio::sync::Mutex<()>>,
    setting: Setting,
) {
    let _turn = turn.lock().await;
    let host = engine.host();
    match setting {
        Setting::Logging => {
            workspace_open::configure_logging(&engine, &host.sidecar_log_level()).await;
        }
        Setting::Analyzers => {
            workspace_open::configure_analyzers(&engine, &host.analyzers.get()).await;
            super::refresh_after(host, PullStore::invalidate);
        }
    }
}

/// Replace validated policy and refresh affected reports. Each compiler is sent
/// the policy on its own: one busy loading a solution never holds the session
/// every pull needs, the caller, or the other compiler. [DIAG-CONFIG] (#723)
pub fn configure(host: &Host, config: &DiagnosticsConfig) -> Result<()> {
    super::with_session(host, |session| {
        session.store.invalidate();
        session.config = config.clone();
        Ok(())
    })?;
    let (turns, runtime) = turns(host)?;
    for (engine, turn) in turns {
        drop(runtime.spawn(push_policy(engine, turn)));
    }
    super::invalidate(host)
}

/// Send `engine` the live policy once its previous push is done, then refresh
/// the reports it analyzes under it.
async fn push_policy(engine: Arc<SidecarManager>, turn: Arc<tokio::sync::Mutex<()>>) {
    let _turn = turn.lock().await;
    let config = super::configuration(engine.host());
    let pushed = crate::workspace_open::configure_diagnostics(
        &engine,
        config.analyzers_enabled,
        config.auto_restore_on_open,
    )
    .await;
    match pushed {
        Ok(()) => super::refresh_after(engine.host(), PullStore::invalidate),
        Err(error) => warn!(sidecar = %engine.name(), %error, "Diagnostic policy not applied"),
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
