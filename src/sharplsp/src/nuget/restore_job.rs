//! The background `dotnet restore` that follows a package edit, reported to
//! the editor as `sharplsp/nuget/restoreProgress` notifications. [NUGET-REQUESTS]
//!
//! A successful restore also refreshes vulnerable-package diagnostics: the
//! audit runs during restore, so the scan cache is stale the moment it ends.
//! [PKG-VULN-DIAG]

use std::sync::Arc;

use crossbeam_channel::Sender;
use lsp_server::{Message, Notification};
use tracing::{error, info};

use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;

use super::{lanes, types};

/// The C# and F# sidecars, in that order: a restored project's diagnostics
/// re-request through the one that owns its language. [PKG-VULN-DIAG]
pub(crate) type Engines<'a> = [Option<&'a Arc<SidecarManager>>; 2];

/// Spawn a background `dotnet restore` for `target` and stream its phases.
/// "Started" is sent synchronously so the UI reacts before the task is scheduled.
pub(super) fn spawn_restore(
    host: &Host,
    handle: &tokio::runtime::Handle,
    sender: Sender<Message>,
    target: &types::NuGetTarget,
    modified_files: Vec<String>,
    [csharp, fsharp]: Engines<'_>,
) {
    let target_id = target.id.clone();
    let target_dir = crate::paths::directory_of(&target.path);
    let lane = lanes::lane(host, &target.path);
    let owner = if crate::paths::has_extension(&target.path, &["fsproj"]) {
        fsharp
    } else {
        csharp
    }
    .cloned();
    let project = target.path.clone();
    // The project file just changed on disk: invalidate the cached audit scan
    // now so any concurrent scan waits behind this restore's lane lock instead
    // of serving pre-edit findings (#651).
    super::vulnerability::invalidate_restored(host, &project);
    let host = host.clone();
    let sender_for_refresh = sender.clone();
    let refresh_handle = handle.clone();
    send_restore_progress(&sender, &target_id, types::RestorePhase::Started, None);
    drop(handle.spawn(async move {
        let (phase, message) = match (target_dir, lane) {
            (Some(dir), Ok(lane)) => {
                let _turn =
                    lanes::package_restore_turn(&lane, &host.nuget.workspace_restores).await;
                send_restore_progress(
                    &sender,
                    &target_id,
                    types::RestorePhase::Restoring,
                    Some(format!("Restoring {}", modified_files.join(", "))),
                );
                let outcome = run_restore(&dir, &target_id).await;
                if matches!(outcome.0, types::RestorePhase::Succeeded) {
                    super::vulnerability::invalidate_restored(&host, &project);
                }
                outcome
            }
            _ => (
                types::RestorePhase::Failed,
                "cannot determine restore directory".to_owned(),
            ),
        };
        if matches!(phase, types::RestorePhase::Succeeded) {
            // A project's audit also decides what its props files report: a
            // finding anchors on whichever file declares the version.
            for audited in super::vulnerability::audited_files(&project) {
                crate::diagnostics::publish_after_restore(
                    &host,
                    &refresh_handle,
                    &sender_for_refresh,
                    owner.as_ref(),
                    &audited,
                );
            }
        }
        send_restore_progress(&sender, &target_id, phase, Some(message));
    }));
}

/// How long one `dotnet restore` may run before it is abandoned and killed:
/// an unreachable feed must not hold a project's lane or leak a child forever.
const RESTORE_TIMEOUT: std::time::Duration = std::time::Duration::from_mins(5);

/// Run `dotnet restore` in `dir` and classify its outcome as a final phase.
async fn run_restore(dir: &std::path::Path, target_id: &str) -> (types::RestorePhase, String) {
    let mut command = tokio::process::Command::new("dotnet");
    let _ = command.arg("restore").current_dir(dir);
    crate::utils::hide_console_window_tokio(&mut command);
    run_bounded(command, target_id, RESTORE_TIMEOUT).await
}

/// Run `command` with `kill_on_drop(true)` and a hard `timeout`, classifying
/// success, non-zero exit, timeout, and spawn error as a [`types::RestorePhase`].
async fn run_bounded(
    mut command: tokio::process::Command,
    target_id: &str,
    timeout: std::time::Duration,
) -> (types::RestorePhase, String) {
    let _ = command.kill_on_drop(true);
    match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            info!("nuget restore succeeded for {target_id}");
            (
                types::RestorePhase::Succeeded,
                "Restore succeeded".to_owned(),
            )
        }
        Ok(Ok(output)) => {
            error!(target_id, exit_code = ?output.status.code(), "NuGet restore failed");
            (types::RestorePhase::Failed, failure_output(output))
        }
        Ok(Err(err)) => {
            error!("nuget restore spawn failed for {target_id}: {err}");
            (types::RestorePhase::Failed, format!("spawn failed: {err}"))
        }
        Err(_) => {
            error!(target_id, ?timeout, "NuGet restore timed out");
            (
                types::RestorePhase::Failed,
                format!("dotnet restore timed out after {timeout:?}"),
            )
        }
    }
}

/// `MSBuild` reports failures on stdout too, so both streams are the diagnostic.
fn failure_output(output: std::process::Output) -> String {
    [output.stdout, output.stderr]
        .into_iter()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .filter(|message| !message.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Send a `sharplsp/nuget/restoreProgress` notification to the client.
fn send_restore_progress(
    sender: &Sender<Message>,
    target_id: &str,
    phase: types::RestorePhase,
    message: Option<String>,
) {
    let params = types::RestoreProgressParams {
        target_id: target_id.to_string(),
        phase,
        message,
    };
    let params = match serde_json::to_value(&params) {
        Ok(value) => value,
        Err(err) => {
            error!("failed to serialize RestoreProgressParams: {err}");
            return;
        }
    };
    let notification = Notification {
        method: "sharplsp/nuget/restoreProgress".to_string(),
        params,
    };
    if let Err(err) = sender.send(Message::Notification(notification)) {
        error!("failed to send restoreProgress notification: {err}");
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[tokio::test]
    async fn run_bounded_kills_a_hung_process_and_reports_timeout() {
        let mut command = if cfg!(windows) {
            let mut cmd = tokio::process::Command::new("ping");
            let _ = cmd.args(["-n", "60", "127.0.0.1"]);
            cmd
        } else {
            let mut cmd = tokio::process::Command::new("sleep");
            let _ = cmd.arg("60");
            cmd
        };
        let _ = command.stdout(std::process::Stdio::null());
        let budget = Duration::from_millis(150);
        let started = Instant::now();

        let (phase, message) = run_bounded(command, "hung-project", budget).await;

        assert!(matches!(phase, types::RestorePhase::Failed));
        assert!(
            message.contains("timed out"),
            "expected timeout message, got: {message}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "bounded restore must not wait for the 60s child"
        );
    }
}
