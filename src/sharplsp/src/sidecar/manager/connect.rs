//! Start a compiler and connect to it, backing off when it will not start.
//! Implements [SIDECAR-STARTUP-HANDSHAKE] and [SIDECAR-RECOVERY-BACKOFF].

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, Command};
use tracing::{debug, info, warn};

use super::launch::{LOG_LEVEL_VAR, connect_transport, sidecar_log_level};
use super::{CompilerEvent, INITIAL_BACKOFF, MAX_BACKOFF, READY_TIMEOUT, SidecarManager, shutdown};
use crate::sidecar::transport::FramedTransport;

impl SidecarManager {
    /// Spawn and connect unless `connection` already holds a transport. The
    /// caller holds the transport lock during the entire spawn, so no
    /// concurrent caller can spawn a duplicate process.
    pub(super) async fn connect_if_needed(
        &self,
        connection: &mut Option<FramedTransport>,
    ) -> Result<()> {
        if connection.is_some() {
            return Ok(());
        }

        self.enforce_spawn_backoff().await?;

        match self.spawn_process().await {
            Ok((child, mut transport)) => {
                if let Some(mut notifications) = transport.take_notifications() {
                    let sender = self.notifications_tx.clone();
                    drop(tokio::spawn(async move {
                        while let Some(notification) = notifications.recv().await {
                            if notification.method.as_deref()
                                == Some(crate::load_progress::SIDECAR_METHOD)
                            {
                                continue; // The IPC decoder already queued this step.
                            }
                            if sender.send(CompilerEvent::Sidecar(notification)).is_err() {
                                return;
                            }
                        }
                    }));
                }
                *self.child.lock().await = Some(child);
                *connection = Some(transport);
                let _previous = self.connections.fetch_add(1, Ordering::AcqRel);
                *self.backoff.lock().await = INITIAL_BACKOFF;
                *self.spawn_retry_after.lock().await = None;
                self.activity.note();
                info!(sidecar = %self.name, "Sidecar connected");
                // A new compiler generation: an answer its predecessor gave, or
                // one given while it was down, is not this one's. [REFERENCES-SALSA]
                self.host.memo.invalidate();
                Ok(())
            }
            Err(err) => {
                self.record_spawn_failure().await;
                Err(err)
            }
        }
    }

    /// Refuse a respawn while a prior spawn failure's backoff window is open.
    /// Without this, `request` would relaunch a doomed sidecar with zero delay
    /// on every semantic LSP request (#152).
    async fn enforce_spawn_backoff(&self) -> Result<()> {
        let retry_after = *self.spawn_retry_after.lock().await;
        if let Some(until) = retry_after {
            let now = Instant::now();
            if now < until {
                let remaining = (until - now).as_millis();
                bail!("sidecar spawn in backoff; {remaining}ms until retry");
            }
        }
        Ok(())
    }

    /// Double the shared backoff, capped at `MAX_BACKOFF`, and return the delay
    /// it held before: the one this failure must wait out.
    pub(super) async fn grow_backoff(&self) -> Duration {
        let mut backoff = self.backoff.lock().await;
        let delay = *backoff;
        *backoff = (*backoff * 2).min(MAX_BACKOFF);
        delay
    }

    /// Record a spawn-time failure: grow the shared backoff (as crashes do) and
    /// arm the retry gate so the next respawn waits out the delay (#152).
    async fn record_spawn_failure(&self) {
        let delay = self.grow_backoff().await;
        *self.spawn_retry_after.lock().await = Some(Instant::now() + delay);
        warn!(
            sidecar = %self.name,
            delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            "Sidecar spawn failed; backing off before respawn"
        );
    }

    /// Spawn the sidecar process and connect via Unix socket.
    /// Returns the child process and transport for the caller to store.
    /// TODO `[SIDECAR-STARTUP-SPAWN]`: pass `--endpoint`, generation, and protocol (the parent PID is passed).
    async fn spawn_process(&self) -> Result<(Child, FramedTransport)> {
        info!(sidecar = %self.name, "Spawning sidecar");

        // TODO [SIDECAR-STARTUP-ENDPOINT]: never unlink a pre-existing unowned socket.
        #[cfg(unix)]
        drop(tokio::fs::remove_file(&self.socket_path).await);

        info!(
            sidecar = %self.name,
            command = %self.spawn_command,
            args = ?self.spawn_args,
            socket = %self.socket_path,
            "Spawning sidecar process"
        );
        let mut command = Command::new(&self.spawn_command);
        let _ = command
            .args(&self.spawn_args)
            .env(LOG_LEVEL_VAR, sidecar_log_level())
            .kill_on_drop(true)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit());
        #[cfg(unix)]
        let _ = command.process_group(0);
        crate::utils::hide_console_window_tokio(&mut command);
        let mut child = command.spawn().with_context(|| {
            format!(
                "failed to spawn {} sidecar: command={:?} args={:?}",
                self.name, self.spawn_command, self.spawn_args
            )
        })?;
        info!(sidecar = %self.name, pid = child.id().unwrap_or(0), "Sidecar process spawned");

        match self.connect_launched_child(&mut child).await {
            Ok(transport) => Ok((child, transport)),
            Err(error) => {
                if let Err(cleanup) = shutdown::terminate_child(&mut child).await {
                    warn!(sidecar = %self.name, %cleanup, "Could not reap a failed sidecar launch");
                }
                Err(error)
            }
        }
    }

    /// Connect after the child published its endpoint, or let the caller terminate it.
    async fn connect_launched_child(&self, child: &mut Child) -> Result<FramedTransport> {
        let socket_path = self.wait_for_ready(child).await?;
        connect_transport(&socket_path, self.progress_output()).await
    }

    /// TODO `[SIDECAR-STARTUP-HANDSHAKE]`: parse and validate versioned READY JSON.
    async fn wait_for_ready(&self, child: &mut Child) -> Result<String> {
        let stdout = child.stdout.take().context("no stdout")?;
        let mut reader = tokio::io::BufReader::new(stdout);
        let mut line = String::new();

        tokio::time::timeout(READY_TIMEOUT, async {
            loop {
                line.clear();
                let bytes = reader.read_line(&mut line).await.context("read stdout")?;
                if bytes == 0 {
                    // #150: a bare "exited before READY" is undiagnosable (it is
                    // exactly what made #110 take multiple log uploads). Reap the
                    // child for its exit status and point at the sidecar log dir,
                    // whose FATAL line the host inherits via the child's stderr.
                    let status = match child.wait().await {
                        Ok(status) => status.to_string(),
                        Err(err) => format!("unknown exit status: {err}"),
                    };
                    let log_dir = std::env::temp_dir().join("sharplsp-logs");
                    bail!(
                        "sidecar exited before READY ({status}); sidecar logs: {}",
                        log_dir.display()
                    );
                }
                if let Some(path) = line.trim().strip_prefix("READY:") {
                    info!(
                        sidecar = %self.name,
                        socket = %path,
                        "Sidecar ready"
                    );
                    // Keep consuming stdout for the life of this child: it now
                    // carries out-of-band `SHARPLSP-EVENT` lines, and an unread
                    // pipe would eventually fill and block the sidecar.
                    drop(tokio::spawn(forward_stdout_events(
                        reader,
                        self.events_tx.clone(),
                        self.name.clone(),
                    )));
                    return Ok(path.to_string());
                }
            }
        })
        .await
        .context("timeout waiting for sidecar READY")?
    }
}

/// Forward post-READY `SHARPLSP-EVENT` stdout lines from a sidecar child into
/// the manager's event channel, so out-of-band notifications (e.g. a settled
/// file-based restore) reach the host without a socket round-trip — and so
/// the pipe can never fill and block the sidecar. Ends at child exit (EOF);
/// each respawned child gets its own forwarder wired to the same channel.
/// [SCRIPT-FILEBASED-REFERENCES-FALLBACK]
async fn forward_stdout_events(
    mut reader: tokio::io::BufReader<tokio::process::ChildStdout>,
    events: tokio::sync::mpsc::UnboundedSender<String>,
    sidecar: String,
) {
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if let Some(event) = line.trim().strip_prefix("SHARPLSP-EVENT ") {
            debug!(sidecar = %sidecar, event = %event, "Sidecar event");
            if events.send(event.to_string()).is_err() {
                return;
            }
        }
    }
}
