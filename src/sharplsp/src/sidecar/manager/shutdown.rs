//! Graceful sidecar shutdown: `[SIDECAR-SHUTDOWN-PROTOCOL]` (GitHub #172).
//!
//! One correlated `shutdown` request, a bounded wait for ITS acknowledgement,
//! then a bounded wait for the process to exit on its own. The sidecar flushes
//! that acknowledgement before it stops (`[SIDECAR-SHUTDOWN-ACK]`), so a hard
//! kill is left for a sidecar that did not answer, or answered and stayed.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::process::Child;
use tracing::{info, warn};

use super::super::protocol::Envelope;
use super::super::transport::FramedTransport;
use super::SidecarManager;

/// How long the sidecar has to acknowledge `shutdown`.
const ACK_BUDGET: Duration = Duration::from_secs(1);

/// The whole graceful budget. What the acknowledgement leaves of it is the
/// sidecar's time to exit on its own.
const GRACEFUL_BUDGET: Duration = Duration::from_secs(5);

impl SidecarManager {
    /// Stop the sidecar: acknowledgement first, then its own exit, and a kill
    /// only when either is missing. Idempotent — a stopped manager has no
    /// connection to ask and no process to reap.
    pub async fn shutdown(&self) {
        self.shutting_down
            .store(true, std::sync::atomic::Ordering::Release);
        self.workspace_open_notify.notify_waiters();
        info!(sidecar = %self.name, "Shutting down sidecar");
        // A warm-up or code lens in flight holds the compiler's one request
        // slot; waiting it out would spend the acknowledgement budget.
        self.preemption.preempt_all();
        let started = Instant::now();
        let group = self.child.lock().await.as_ref().and_then(owned_group);
        let acknowledged = self.request_shutdown_ack().await;
        let child = self.child.lock().await.take();
        if let Some(mut child) = child {
            let remaining = GRACEFUL_BUDGET.saturating_sub(started.elapsed());
            reap(&self.name, &mut child, group, acknowledged, remaining).await;
        }
    }

    /// Ask the live connection to acknowledge `shutdown`, then close IPC
    /// either way. Let an in-flight request release its FIFO transport slot
    /// within the acknowledgement budget. [SIDECAR-SHUTDOWN-PROTOCOL]
    async fn request_shutdown_ack(&self) -> bool {
        let Ok(mut connection) = tokio::time::timeout(ACK_BUDGET, self.transport.lock()).await
        else {
            warn!(sidecar = %self.name, "Sidecar request did not settle before shutdown");
            return false;
        };
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let acknowledged = match connection.as_mut() {
            Some(transport) => request_ack(transport, id).await.map_or_else(
                |error| {
                    warn!(sidecar = %self.name, error = %format!("{error:#}"), "Sidecar did not acknowledge shutdown");
                    false
                },
                |()| true,
            ),
            None => false,
        };
        *connection = None;
        acknowledged
    }
}

/// Send `shutdown` as request `id` and wait, within [`ACK_BUDGET`], for the
/// acknowledgement of THAT request.
async fn request_ack(transport: &mut FramedTransport, id: u32) -> Result<()> {
    let request = Envelope::request(id, "shutdown", rmp_serde::to_vec("shutdown")?);
    tokio::time::timeout(ACK_BUDGET, async {
        transport.write_envelope(&request).await?;
        let reply = transport
            .read_envelope()
            .await?
            .context("the sidecar closed IPC without acknowledging")?;
        verify_ack(&reply, id)
    })
    .await
    .context("no acknowledgement within the budget")?
}

/// The reply answers request `id` with `ok`, and nothing else.
fn verify_ack(reply: &Envelope, id: u32) -> Result<()> {
    if reply.id != Some(id) {
        bail!(
            "the reply answers request {:?}, not shutdown request {id}",
            reply.id
        );
    }
    if let Some(error) = &reply.error {
        bail!("the sidecar refused shutdown: {error}");
    }
    let word: String =
        rmp_serde::from_slice(&reply.payload).context("undecodable acknowledgement")?;
    if word != "ok" {
        bail!("unexpected acknowledgement {word:?}");
    }
    Ok(())
}

/// End the child. One that acknowledged gets `remaining` to exit on its own;
/// one that did not, or overstays, is killed.
async fn reap(
    name: &str,
    child: &mut Child,
    group: Option<u32>,
    acknowledged: bool,
    remaining: Duration,
) {
    let group = group
        .filter(|pid| child.id() == Some(*pid))
        .or_else(|| owned_group(child));
    if acknowledged && exits_on_its_own(name, child, group, remaining).await {
        return;
    }
    warn!(sidecar = %name, acknowledged, "Killing sidecar");
    if let Err(error) = terminate_group_or_child(child, group).await {
        warn!(sidecar = %name, %error, "Killing the sidecar failed");
    }
}

/// Check whether the live child is the leader of its own Unix process group.
fn owned_group(child: &Child) -> Option<u32> {
    #[cfg(unix)]
    return child.id().filter(|&id| {
        unix_pid(id).is_some_and(|pid| rustix::process::getpgid(Some(pid)).ok() == Some(pid))
    });
    #[cfg(not(unix))]
    let _ = child;
    #[cfg(not(unix))]
    None
}

/// Signal the child's verified Unix group, then reap the child.
/// Windows uses the compiler's own Job Object. [SIDECAR-PROCESS-TREE]
pub(super) async fn terminate_child(child: &mut Child) -> std::io::Result<()> {
    terminate_group_or_child(child, owned_group(child)).await
}

/// Kill the verified group when available, otherwise kill the direct child.
async fn terminate_group_or_child(child: &mut Child, group: Option<u32>) -> std::io::Result<()> {
    if signal_owned_group(group) {
        return child.wait().await.map(|_| ());
    }
    child.kill().await
}

#[cfg(unix)]
/// Convert the process handle's unsigned ID to a positive Unix PID.
fn unix_pid(id: u32) -> Option<rustix::process::Pid> {
    i32::try_from(id)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
}

/// Signal all members of a verified group while its leader's PID is still held.
fn signal_owned_group(group: Option<u32>) -> bool {
    #[cfg(unix)]
    if let Some(pid) = group.and_then(unix_pid) {
        return match rustix::process::kill_process_group(pid, rustix::process::Signal::KILL) {
            Ok(()) => true,
            Err(rustix::io::Errno::SRCH) => false,
            Err(error) => {
                warn!(%error, "Could not signal the sidecar's process group");
                false
            }
        };
    }
    #[cfg(not(unix))]
    let _ = group;
    false
}

/// Reap a gracefully exited child after cleaning up any remaining group members.
async fn wait_then_reap(
    child: &mut Child,
    group: Option<u32>,
) -> std::io::Result<std::process::ExitStatus> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(pid) = group.and_then(unix_pid) {
        await_group_leader_exit(pid).await?;
        // The exited leader still owns its PID. Reaping first could let the OS
        // assign the same ID to an unrelated process group. [SIDECAR-PROCESS-TREE]
        let _signaled = signal_owned_group(group);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = group;
    child.wait().await
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Observe a child's exit without releasing its PID.
async fn await_group_leader_exit(pid: rustix::process::Pid) -> std::io::Result<()> {
    use rustix::process::{WaitId, WaitIdOptions, waitid};

    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    loop {
        match waitid(WaitId::Pid(pid), options) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) | Err(rustix::io::Errno::INTR) => (),
            Err(error) => return Err(error.into()),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Whether the child exits by itself within `remaining`. An exit that is not
/// clean is a failure, logged as one, though a process that is gone needs no kill.
async fn exits_on_its_own(
    name: &str,
    child: &mut Child,
    group: Option<u32>,
    remaining: Duration,
) -> bool {
    match tokio::time::timeout(remaining, wait_then_reap(child, group)).await {
        Ok(Ok(status)) if status.success() => {
            info!(sidecar = %name, success = true, code = ?status.code(), "Sidecar acknowledged shutdown and exited on its own");
            true
        }
        Ok(Ok(status)) => {
            warn!(sidecar = %name, code = ?status.code(), "Sidecar acknowledged shutdown but exited with a failure");
            true
        }
        Ok(Err(error)) => {
            warn!(sidecar = %name, %error, "Waiting for the sidecar to exit failed");
            false
        }
        Err(_) => {
            warn!(sidecar = %name, budget_ms = remaining.as_millis(), "Sidecar acknowledged shutdown but did not exit");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use tokio::process::Command;

    use super::*;

    /// A child that exits with `code` at once.
    fn spawn_exiting(code: u8) -> Child {
        let exit = format!("exit {code}");
        let (program, flag) = if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        };
        Command::new(program)
            .args([flag, exit.as_str()])
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    /// A log sink the test reads back.
    #[derive(Clone, Default)]
    struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A child that outlives every budget here.
    fn spawn_lingering() -> Child {
        let (program, args): (&str, &[&str]) = if cfg!(windows) {
            ("ping", &["-n", "60", "127.0.0.1"])
        } else {
            ("sleep", &["60"])
        };
        Command::new(program)
            .args(args)
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    /// A connected pair: the host's transport and the scripted sidecar's.
    fn connected() -> (FramedTransport, FramedTransport) {
        let (host, sidecar) = tokio::io::duplex(4096);
        (
            FramedTransport::from_stream(host),
            FramedTransport::from_stream(sidecar),
        )
    }

    /// The sidecar's side: read the request, answer it with `reply(request)`.
    async fn answer(
        mut sidecar: FramedTransport,
        reply: impl FnOnce(&Envelope) -> Envelope,
    ) -> Envelope {
        let request = sidecar.read_envelope().await.unwrap().unwrap();
        sidecar.write_envelope(&reply(&request)).await.unwrap();
        request
    }

    /// A response to `id` carrying `word`, or refusing with `error`.
    fn response(id: Option<u32>, word: &str, error: Option<&str>) -> Envelope {
        Envelope {
            id,
            method: None,
            payload: rmp_serde::to_vec(word).unwrap(),
            error: error.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn the_correlated_ok_is_an_acknowledgement() {
        let (mut host, sidecar) = connected();
        let peer = tokio::spawn(answer(sidecar, |request| response(request.id, "ok", None)));

        let acknowledged = request_ack(&mut host, 7).await;
        let request = peer.await.unwrap();

        assert!(acknowledged.is_ok(), "{acknowledged:?}");
        assert_eq!(request.id, Some(7), "one correlated request");
        assert_eq!(request.method.as_deref(), Some("shutdown"));
    }

    #[tokio::test]
    async fn a_reply_to_another_request_or_a_refusal_is_no_acknowledgement() {
        let cases: [(Option<u32>, &str, Option<&str>, &str); 3] = [
            (Some(6), "ok", None, "not shutdown request 7"),
            (Some(7), "ok", Some("busy"), "refused shutdown: busy"),
            (Some(7), "pong", None, "unexpected acknowledgement"),
        ];
        for (id, word, error, why) in cases {
            let (mut host, sidecar) = connected();
            let peer = tokio::spawn(answer(sidecar, move |_| response(id, word, error)));
            let refused = request_ack(&mut host, 7).await.unwrap_err();
            drop(peer.await.unwrap());
            assert!(
                format!("{refused:#}").contains(why),
                "{refused:#} must say {why}"
            );
        }
    }

    #[tokio::test]
    async fn silence_or_a_closed_connection_ends_the_wait_within_the_budget() {
        let (mut host, _silent) = connected();
        let started = Instant::now();
        let silence = request_ack(&mut host, 1).await.unwrap_err();
        assert!(
            format!("{silence:#}").contains("within the budget"),
            "{silence:#}"
        );
        assert!(
            started.elapsed() < ACK_BUDGET * 3,
            "the budget bounds the wait"
        );

        let (mut host, sidecar) = connected();
        let peer = tokio::spawn(async move {
            let mut sidecar = sidecar;
            drop(sidecar.read_envelope().await.unwrap());
        });
        let closed = request_ack(&mut host, 2).await.unwrap_err();
        peer.await.unwrap();
        assert!(
            format!("{closed:#}").contains("without acknowledging"),
            "{closed:#}"
        );
    }

    /// The exit status determines the log level. A sidecar that has already
    /// exited keeps its original status. [SIDECAR-SHUTDOWN-PROTOCOL], [SIDECAR-OBSERVABILITY]
    #[tokio::test]
    async fn an_acknowledged_sidecar_exits_on_its_own() {
        for (code, level, message) in [
            (0, "INFO", "exited on its own"),
            (3, "WARN", "exited with a failure"),
        ] {
            let sink = Captured::default();
            let writer = sink.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .finish();
            let _logging = tracing::subscriber::set_default(subscriber);
            let mut child = spawn_exiting(code);
            reap("test", &mut child, None, true, GRACEFUL_BUDGET).await;
            let status = child.wait().await.unwrap();
            let logged = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
            assert_eq!(status.code(), Some(i32::from(code)), "{status}");
            assert!(
                logged.contains(level) && logged.contains(message),
                "{logged}"
            );
            assert!(logged.contains(&format!("code=Some({code})")), "{logged}");
            assert!(!logged.contains("Killing sidecar"), "{logged}");
            assert_eq!(logged.contains("exited on its own"), code == 0, "{logged}");
        }
    }

    /// Acknowledged but staying: killed once its budget runs out. Never
    /// acknowledged: killed at once, however long the budget.
    #[tokio::test]
    async fn a_sidecar_that_stays_or_never_acknowledged_is_killed() {
        let short = Duration::from_millis(300);
        for (acknowledged, budget, waits) in [
            (true, short, short),
            (false, GRACEFUL_BUDGET, Duration::ZERO),
        ] {
            let mut child = spawn_lingering();
            let started = Instant::now();
            reap("test", &mut child, None, acknowledged, budget).await;
            let status = child.wait().await.unwrap();
            assert!(
                !status.success(),
                "acknowledged={acknowledged}: killed, {status}"
            );
            assert!(
                started.elapsed() >= waits,
                "acknowledged={acknowledged}: waits {waits:?}"
            );
            assert!(
                started.elapsed() < GRACEFUL_BUDGET,
                "acknowledged={acknowledged}: and no more"
            );
        }
    }

    #[tokio::test]
    async fn shutdown_asks_the_live_connection_then_closes_it_and_is_idempotent() {
        let (host, sidecar) = tokio::io::duplex(4096);
        let manager = SidecarManager::connected_to_stream_for_tests(host).await;
        let peer = tokio::spawn(answer(FramedTransport::from_stream(sidecar), |request| {
            response(request.id, "ok", None)
        }));

        manager.shutdown().await;
        let request = peer.await.unwrap();
        assert_eq!(request.method.as_deref(), Some("shutdown"));
        assert!(manager.is_shutting_down());
        assert!(manager.transport.lock().await.is_none(), "IPC is closed");

        manager.shutdown().await;
        assert!(
            manager.transport.lock().await.is_none(),
            "a second shutdown is a no-op"
        );
        assert!(manager.child.lock().await.is_none());
    }
}
