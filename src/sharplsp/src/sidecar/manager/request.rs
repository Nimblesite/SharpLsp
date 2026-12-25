//! The bounded, cancellable requests a compiler answers one at a time.
//! Implements [SIDECAR-IPC-DRIVER], [SIDECAR-IPC-TIMEOUT] and [SIDECAR-RECOVERY-EXITED].

use std::time::Duration;

use anyhow::{Result, bail};
use tracing::{Instrument as _, error, warn};

use super::{REQUEST_TIMEOUT, SidecarManager, WORKSPACE_OPEN_TIMEOUT, slow, warm_up};
use crate::sidecar::transport::{FramedTransport, Undelivered};

impl SidecarManager {
    /// Send a request to the sidecar and wait for the response.
    ///
    /// Bounded by a per-method budget: without one, a wedged sidecar handler
    /// blocks the LSP main loop forever — the health monitor deliberately
    /// skips pinging while a request holds the transport, so recovery would
    /// never fire. See `[SIDECAR-IPC-TIMEOUT]`.
    pub async fn request(&self, method: &str, payload: Vec<u8>) -> Result<Vec<u8>> {
        self.request_with_budget(method, payload, request_budget(method))
            .await
    }

    /// Send a request to the sidecar without waiting on `pending_workspace_opens`
    /// (for requests made while already holding `lock_workspace()`).
    pub(crate) async fn request_holding_workspace(
        &self,
        method: &str,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>> {
        self.request_budgeted(method, payload, request_budget(method), None, false)
            .await
    }

    /// [`SidecarManager::request`] with an explicit response budget — health
    /// pings use a much shorter one than semantic requests.
    pub(super) async fn request_with_budget(
        &self,
        method: &str,
        payload: Vec<u8>,
        budget: Duration,
    ) -> Result<Vec<u8>> {
        self.request_budgeted(method, payload, budget, None, true)
            .await
    }

    /// Propagate the real diagnostic request lifetime through serialized compiler IPC.
    pub async fn request_cancellable(
        &self,
        method: &str,
        payload: Vec<u8>,
        cancel: Option<&lspkit_server::CancellationToken>,
    ) -> Result<Vec<u8>> {
        self.request_budgeted(method, payload, request_budget(method), cancel, true)
            .await
    }

    /// Acquire the serialized compiler session with a cancellable wait and bounded exchange.
    /// One FIFO acquisition covers connecting, numbering and exchange, preventing overtaking.
    /// Implements [SIDECAR-IPC-DRIVER].
    async fn request_budgeted(
        &self,
        method: &str,
        payload: Vec<u8>,
        budget: Duration,
        cancel: Option<&lspkit_server::CancellationToken>,
        wait_open: bool,
    ) -> Result<Vec<u8>> {
        if self.is_shutting_down() {
            bail!("{} sidecar is shutting down", self.name);
        }
        // An interactive request cancels the background work ahead of it before
        // it waits its turn — read-ahead included, so it never waits behind a
        // held read-ahead for the load. [SHARPLSP-FEATURES-CODE-LENS] [PERF-PROGRESSIVE-LOAD]
        self.preemption.preempt_for(method);
        if wait_open {
            self.wait_for_pending_open(method, cancel).await?;
        }
        let background = self.preemption.begin(method, cancel);
        let cancel = background.as_ref().map(|work| &work.token).or(cancel);
        let mut transport_guard =
            lspkit::sidecar::cancellation::until_cancelled(self.transport.lock(), cancel).await?;
        self.session.remember(method, &payload)?;
        let answer = self
            .deliver(&mut transport_guard, method, payload, budget, cancel)
            .await;
        drop(transport_guard);
        answer
    }

    /// Ask a compiler whose transport the caller already holds, so the caller
    /// never waits for a turn. [SHARPLSP-ARCHITECTURE-ROUTING]
    pub(super) async fn request_held(
        &self,
        connection: &mut Option<FramedTransport>,
        method: &str,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>> {
        if self.is_shutting_down() {
            bail!("{} sidecar is shutting down", self.name);
        }
        self.session.remember(method, &payload)?;
        self.deliver(connection, method, payload, request_budget(method), None)
            .await
    }

    /// Ask the held compiler, or a new one when the held one died before the request
    /// reached it: its process may exit after [`Self::discard_exited`] saw it running.
    /// Modelled by `retryStep` in `src/proofs/SidecarProtocol.lean`.
    async fn deliver(
        &self,
        connection: &mut Option<FramedTransport>,
        method: &str,
        payload: Vec<u8>,
        budget: Duration,
        cancel: Option<&lspkit_server::CancellationToken>,
    ) -> Result<Vec<u8>> {
        let held = connection.is_some();
        let sent = self.serve(connection, method, payload.clone(), budget, cancel);
        match sent.await {
            Err(error) if held && error.is::<Undelivered>() => {
                warn!(sidecar = %self.name, method, %error, "Compiler gone; asking a new one");
                self.serve(connection, method, payload, budget, cancel)
                    .await
            }
            answered => answered,
        }
    }

    /// Connect to a compiler that runs, and exchange one request with it.
    async fn serve(
        &self,
        connection: &mut Option<FramedTransport>,
        method: &str,
        payload: Vec<u8>,
        budget: Duration,
        cancel: Option<&lspkit_server::CancellationToken>,
    ) -> Result<Vec<u8>> {
        self.discard_exited(connection).await;
        let fresh = connection.is_none();
        self.connect_if_needed(connection).await?;
        let exported = crate::telemetry::sidecar_span(&self.host, &self.name, method);
        let exchange = self
            .request_connected(connection, method, payload, budget, fresh, cancel)
            .instrument(exported);
        slow::observed(&self.name, method, slow::SLOW_REQUEST, exchange).await
    }

    /// Tear down the connection after a request timeout. The late response
    /// would otherwise be handed to the next caller and desync the framed
    /// protocol, so the transport is dropped and the process killed — the
    /// next request respawns a clean sidecar. `[SIDECAR-IPC-TIMEOUT]`
    pub(super) async fn fail_timed_out_request<T>(
        &self,
        transport: &mut Option<FramedTransport>,
        method: &str,
        id: u32,
        budget: Duration,
    ) -> Result<T> {
        self.disconnect(transport).await;
        let seconds = budget.as_secs();
        error!(
            sidecar = %self.name,
            method = %method,
            id = id,
            timeout_secs = seconds,
            "Sidecar request timed out; dropping connection for respawn"
        );
        let name = &self.name;
        bail!("{name} sidecar request {method} timed out after {seconds}s")
    }
}

/// Response budget for a sidecar method. `workspace/open` legitimately runs a
/// full `MSBuild` design-time build, and warming one large project a full check;
/// anything else past two minutes is wedged. `[SIDECAR-IPC-TIMEOUT]`
pub(super) fn request_budget(method: &str) -> Duration {
    if method == "workspace/open" || method == warm_up::WARM_UP {
        WORKSPACE_OPEN_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    }
}
