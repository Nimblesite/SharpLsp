//! Pending `workspace/open` barrier so semantic requests never overtake a
//! scheduled open during explorer read-ahead. Only opens of the current
//! selection gate: a superseded open held behind obsolete compiler I/O never
//! blocks the new selection's requests. Implements [PERF-PROGRESSIVE-LOAD]
//! and [SIDECAR-IPC-DRIVER].

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;

use super::SidecarManager;
use super::recovery::workspace_independent;
use crate::host_state::Host;
use crate::pull_diagnostics::state;

/// Selection generations of the scheduled opens still in flight; `None` is
/// an open no selection can supersede (folder, single file, startup).
pub(super) type PendingOpens = Mutex<Vec<Option<u64>>>;

/// RAII guard tracking one scheduled `workspace/open` until its compiler open settles.
pub(crate) struct WorkspaceOpenTicket {
    /// Manager whose pending opens this ticket holds a slot in.
    pub(super) sidecar: Option<Arc<SidecarManager>>,
    /// Selection generation this open belongs to.
    pub(super) generation: Option<u64>,
}

impl WorkspaceOpenTicket {
    /// Release the pending-open slot explicitly (e.g. right after `workspace/open` finishes).
    pub(crate) fn release(&mut self) {
        if let Some(sidecar) = self.sidecar.take() {
            sidecar.settle_open(self.generation);
        }
    }
}

impl Drop for WorkspaceOpenTicket {
    fn drop(&mut self) {
        self.release();
    }
}

/// Methods allowed while a scheduled `workspace/open` (and its read-ahead) is in flight.
fn allowed_before_workspace_open(method: &str) -> bool {
    method == "workspace/open" || method == "shutdown" || workspace_independent(method)
}

/// Whether an open of `generation` still gates requests: it is unsuperseded.
fn gates(host: &Host, generation: Option<u64>) -> bool {
    generation.is_none_or(|generation| state::is_current_workspace(host, generation))
}

impl SidecarManager {
    /// Reserve a pending-open slot for `generation`; waiters re-check, since a
    /// new selection supersedes the opens they waited on.
    pub(super) fn announce_open(&self, generation: Option<u64>) {
        self.pending_workspace_opens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(generation);
        self.wake_open_waiters();
    }

    /// Wake waiters after the active workspace generation advances so requests
    /// parked behind a superseded open re-check immediately.
    pub(crate) fn wake_open_waiters(&self) {
        self.workspace_open_notify.notify_waiters();
    }

    /// Free one slot of `generation` and wake every waiter.
    fn settle_open(&self, generation: Option<u64>) {
        let mut pending = self
            .pending_workspace_opens
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = pending.iter().position(|held| *held == generation) {
            let _settled = pending.swap_remove(at);
        }
        drop(pending);
        self.wake_open_waiters();
    }

    /// Whether any unsuperseded scheduled open is still in flight.
    pub(super) fn open_pending(&self) -> bool {
        self.pending_workspace_opens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|generation| gates(&self.host, *generation))
    }

    /// Whether a request must keep waiting for a scheduled open.
    fn must_wait(&self) -> bool {
        self.open_pending() && !self.is_shutting_down()
    }

    /// Prevent semantic requests from overtaking a current scheduled `workspace/open`.
    pub(super) async fn wait_for_pending_open(
        &self,
        method: &str,
        cancel: Option<&lspkit_server::CancellationToken>,
    ) -> Result<()> {
        if allowed_before_workspace_open(method) {
            return Ok(());
        }
        while self.must_wait() {
            let notified = self.workspace_open_notify.notified();
            tokio::pin!(notified);
            let woken = notified.as_mut().enable();
            if !woken && self.must_wait() {
                lspkit::sidecar::cancellation::until_cancelled(notified, cancel).await?;
            }
        }
        if self.is_shutting_down() {
            anyhow::bail!("{} sidecar is shutting down", self.name);
        }
        Ok(())
    }
}
