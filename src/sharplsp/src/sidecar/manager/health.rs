//! Activity-aware, lock-held sidecar health probing (`[SIDECAR-HEALTH-ACTIVITY]`, #164).
//!
//! Holding the same `try_lock()` guard across the connection check and the
//! `ping` exchange eliminates the TOCTOU window where an ordinary request could
//! enter between checking and pinging, and ensures a background probe never
//! respawns a disconnected sidecar or preempts workspace warm-up.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use tracing::warn;

use super::{PING_INTERVAL, PING_TIMEOUT, SidecarManager};

/// Lock-free monotonic timestamp of the last successful connection or frame exchange.
pub(super) struct ActivityTracker {
    /// Process-local monotonic origin.
    origin: Instant,
    /// Milliseconds elapsed since `origin` at the last successful activity.
    last_ms: AtomicU64,
}

impl Default for ActivityTracker {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            last_ms: AtomicU64::new(0),
        }
    }
}

impl ActivityTracker {
    /// Record successful frame or connection activity right now.
    pub(super) fn note(&self) {
        let elapsed = u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_ms.store(elapsed, Ordering::Release);
    }

    /// How long has passed since the last successful activity.
    pub(super) fn idle_for(&self) -> Duration {
        let now = u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX);
        let last = self.last_ms.load(Ordering::Acquire);
        Duration::from_millis(now.saturating_sub(last))
    }

    /// Remaining time until `idle_threshold` elapses since the last activity, or
    /// `idle_threshold` itself once already idle (avoiding busy loops when skipped
    /// for a disconnected or busy transport).
    pub(super) fn next_probe_delay(&self, idle_threshold: Duration) -> Duration {
        idle_threshold
            .checked_sub(self.idle_for())
            .filter(|remaining| !remaining.is_zero())
            .map_or(idle_threshold, |remaining| {
                remaining.saturating_add(Duration::from_millis(1))
            })
    }
}

impl SidecarManager {
    /// Send one correlated ping over an already-locked transport (`[SIDECAR-IPC-CORRELATION]`).
    pub(super) async fn ping_locked(
        &self,
        connection: &mut Option<crate::sidecar::transport::FramedTransport>,
    ) -> Result<()> {
        let ping_payload = rmp_serde::to_vec("ping")?;
        match self
            .exchange(connection, "ping", ping_payload, PING_TIMEOUT)
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => {
                warn!(sidecar = %self.name, "Health check failed: {err:#}");
                Err(err)
            }
        }
    }

    /// Probe the sidecar only when connected, idle for at least `idle_threshold`,
    /// and no other request owns the transport. Returns `Ok(true)` when a ping
    /// succeeded, `Ok(false)` when skipped (busy, recently active, disconnected,
    /// or shutting down), and `Err` after triggering crash recovery.
    /// Implements `[SIDECAR-HEALTH-ACTIVITY]` and `[SIDECAR-IPC-CORRELATION]`.
    pub(super) async fn probe_idle_health(&self, idle_threshold: Duration) -> Result<bool> {
        if self.is_shutting_down() || self.activity.idle_for() < idle_threshold {
            return Ok(false);
        }
        let Ok(mut guard) = self.transport.try_lock() else {
            return Ok(false);
        };
        if guard.is_none() || self.activity.idle_for() < idle_threshold {
            return Ok(false);
        }
        let checked = self.connection();
        let result = self.ping_locked(&mut guard).await;
        drop(guard);
        match result {
            Ok(()) => Ok(true),
            Err(err) => {
                self.handle_crash(checked).await;
                Err(err)
            }
        }
    }
}

/// Background health monitoring loop — probes the sidecar when idle.
/// Implements `[SIDECAR-HEALTH-ACTIVITY]` (#164).
pub(super) async fn health_loop(sidecar: Arc<SidecarManager>) -> ! {
    health_loop_with(sidecar, PING_INTERVAL).await
}

/// Parameterized health loop so tests can exercise real probe scheduling with short intervals.
async fn health_loop_with(sidecar: Arc<SidecarManager>, interval: Duration) -> ! {
    loop {
        let delay = sidecar.activity.next_probe_delay(interval);
        tokio::time::sleep(delay).await;
        drop(sidecar.probe_idle_health(interval).await);
    }
}

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
mod tests {
    use crate::host_state::Host;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::sidecar::protocol::Envelope;
    use crate::sidecar::transport::FramedTransport;

    /// Spawn a peer answering `ping` frames with `id_delta` offset from request id.
    fn spawn_ping_peer(
        peer_side: tokio::io::DuplexStream,
        pings: Arc<AtomicUsize>,
        id_delta: u32,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut peer = FramedTransport::from_stream(peer_side);
            while let Ok(Some(req)) = peer.read_envelope().await {
                if req.method.as_deref() == Some("ping") {
                    let _ = pings.fetch_add(1, Ordering::SeqCst);
                }
                let reply = Envelope {
                    id: req.id.map(|id| id.wrapping_add(id_delta)),
                    method: None,
                    payload: rmp_serde::to_vec("pong").unwrap_or_default(),
                    error: None,
                };
                if peer.write_envelope(&reply).await.is_err() {
                    break;
                }
            }
        })
    }

    /// Attach a duplex peer to `manager` answering with `id_delta` offset from each request id.
    async fn attach_ping_peer(
        manager: &SidecarManager,
        id_delta: u32,
    ) -> (Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let pings = Arc::new(AtomicUsize::new(0));
        let (host, peer_stream) = tokio::io::duplex(4096);
        let peer = spawn_ping_peer(peer_stream, Arc::clone(&pings), id_delta);
        *manager.transport.lock().await = Some(FramedTransport::from_stream(host));
        (pings, peer)
    }

    /// `[SIDECAR-HEALTH-ACTIVITY]` (#164): idle probe skips disconnected, busy,
    /// and recently active transports; holds the transport lock across ping;
    /// and tears down + backs off on a mismatched pong ID.
    #[tokio::test]
    async fn idle_health_probe_respects_activity_lock_and_correlation() -> Result<()> {
        let host = &Host::default();
        let manager = SidecarManager::new(host, "test", "unused", vec![], "unused");
        assert!(
            !manager.probe_idle_health(Duration::ZERO).await?,
            "disconnected manager skips ping without spawning"
        );

        let (pings, peer) = attach_ping_peer(&manager, 0).await;

        // 1. Recent normal request updates activity -> skips unnecessary ping.
        drop(manager.request("textDocument/hover", Vec::new()).await?);
        assert!(
            !manager.probe_idle_health(Duration::from_secs(5)).await?,
            "recent successful frame activity suppresses idle ping"
        );
        assert_eq!(pings.load(Ordering::SeqCst), 0);

        // 2. Held transport lock skips immediately without waiting or racing.
        let held = manager.transport.lock().await;
        assert!(
            !manager.probe_idle_health(Duration::ZERO).await?,
            "busy transport lock skips ping immediately"
        );
        assert_eq!(pings.load(Ordering::SeqCst), 0);
        drop(held);

        // 3. Idle connected transport sends a correlated ping and succeeds.
        assert!(
            manager.probe_idle_health(Duration::ZERO).await?,
            "idle connected transport completes correlated ping"
        );
        assert_eq!(pings.load(Ordering::SeqCst), 1);
        peer.abort();

        // 4. Mismatched pong ID fails probe, disconnects transport, and grows backoff.
        let (_bad_pings, bad_peer) = attach_ping_peer(&manager, 7).await;
        let probe = manager.probe_idle_health(Duration::ZERO).await;
        assert!(probe.is_err(), "wrong pong ID must fail health probe");
        assert!(
            manager.transport.lock().await.is_none(),
            "wrong pong ID must disconnect transport"
        );
        assert_eq!(
            *manager.backoff.lock().await,
            super::super::INITIAL_BACKOFF * 2,
            "failed health probe grows crash backoff"
        );
        bad_peer.abort();
        Ok(())
    }

    /// `[SIDECAR-IPC-CORRELATION]`: request IDs never wrap to zero.
    #[test]
    fn request_ids_skip_zero_on_wraparound() {
        let host = &Host::default();
        let manager = SidecarManager::new(host, "test", "unused", vec![], "unused");
        manager.next_id.store(u32::MAX, Ordering::Relaxed);
        assert_eq!(manager.next_request_id(), u32::MAX);
        assert_eq!(manager.next_request_id(), 1, "wraparound skips 0");
        assert_eq!(manager.next_request_id(), 2);
    }

    /// `[SIDECAR-HEALTH-ACTIVITY]` (#164): activity just before a scheduled tick
    /// must not defer crash detection by a second full interval; a killed peer is
    /// still detected within one idle threshold plus a small scheduling margin.
    #[tokio::test]
    async fn recent_activity_does_not_double_crash_detection_latency() -> Result<()> {
        let host = &Host::default();
        let interval = Duration::from_millis(200);
        let manager = Arc::new(SidecarManager::new(
            host,
            "test",
            "unused",
            vec![],
            "unused",
        ));
        let (_pings, peer) = attach_ping_peer(&manager, 0).await;
        let monitor = tokio::spawn(health_loop_with(Arc::clone(&manager), interval));

        // Complete a normal request shortly after the loop starts, then kill the peer.
        tokio::time::sleep(Duration::from_millis(60)).await;
        drop(manager.request("textDocument/hover", Vec::new()).await?);
        peer.abort();
        drop(peer.await);

        // A blind fixed sleep wakes at 200ms (140ms idle -> skips) and sleeps until 400ms
        // (340ms after crash); remaining-window scheduling detects the crash by ~260ms.
        tokio::time::sleep(Duration::from_millis(260)).await;
        let disconnected = manager.transport.lock().await.is_none();
        monitor.abort();
        assert!(
            disconnected,
            "crashed sidecar must be detected within one idle interval after last activity"
        );
        Ok(())
    }
}
