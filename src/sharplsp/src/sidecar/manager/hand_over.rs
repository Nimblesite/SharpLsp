//! How an editor buffer reaches a compiler that may be busy: the input loop
//! never waits for one (#237). An idle compiler is told at once, under the one
//! lock acquisition that found it idle; a busy or loading one is owed the path,
//! and the next request hands the latest text over before it is asked. A
//! hand-over that fails keeps what it did not deliver.
//! Modelled in `src/proofs/EditorHandOver.lean`, whose table
//! `hand_over_model_tests.rs` replays on this code.
//! [SHARPLSP-ARCHITECTURE-ROUTING] [PERF-PROGRESSIVE-LOAD]
use std::collections::BTreeSet;

use anyhow::Result;

use super::SidecarManager;
use super::recovery::SessionInputs;
use crate::paths;
use crate::semantic::SidecarDidChangeReq;
use crate::sidecar::transport::FramedTransport;

impl SessionInputs {
    /// Take the first owed path, releasing the mutex before any compiler I/O. It is
    /// taken before its text is read, so an edit during the hand-over owes it again.
    fn next_editor_path(&self) -> Result<Option<String>> {
        self.pending_editor_paths
            .lock()
            .map(|mut paths| paths.pop_first())
            .map_err(|error| anyhow::anyhow!("pending editor paths poisoned: {error}"))
    }

    /// Take every owed path, before a replay reads the buffers it sends.
    pub(super) fn take_editor_paths(&self) -> Result<BTreeSet<String>> {
        self.pending_editor_paths
            .lock()
            .map(|mut paths| std::mem::take(&mut *paths))
            .map_err(|error| anyhow::anyhow!("pending editor paths poisoned: {error}"))
    }
}

impl SidecarManager {
    /// Tell the compiler `path` now holds `text()` (`method` is the change or
    /// the close). Finding the compiler idle and telling it are one lock
    /// acquisition, so no request can slip in between and make the caller
    /// wait; a busy or loading compiler is owed the path instead (`edit`).
    pub(crate) async fn editor_update(
        &self,
        method: &str,
        path: &str,
        text: impl FnOnce() -> Result<String>,
    ) -> Result<()> {
        let told = if self.loading_workspace() {
            None
        } else if let Ok(mut idle) = self.transport.try_lock() {
            Some(self.tell(&mut idle, method, path, text).await)
        } else {
            None
        };
        if !matches!(told, Some(Ok(()))) {
            let _owed = self.defer_editor_update(path);
        }
        told.unwrap_or(Ok(()))
    }

    /// Send one buffer over a transport the caller holds.
    async fn tell(
        &self,
        connection: &mut Option<FramedTransport>,
        method: &str,
        path: &str,
        text: impl FnOnce() -> Result<String>,
    ) -> Result<()> {
        let update = SidecarDidChangeReq {
            file_path: path.to_owned(),
            new_text: text()?,
        };
        let payload = rmp_serde::to_vec(&update)?;
        let _told = self.request_held(connection, method, payload).await?;
        self.buffer_handed_over();
        Ok(())
    }

    /// Owe the compiler `path`: the next request hands its latest text over.
    pub(crate) fn defer_editor_update(&self, path: &str) -> bool {
        self.session
            .pending_editor_paths
            .lock()
            .is_ok_and(|mut paths| {
                let _ = paths.insert(path.to_owned());
                true
            })
    }

    /// Owe the compiler every one of `paths`, which it was not told.
    pub(super) fn owe(&self, paths: &[String]) {
        for path in paths {
            let _owed = self.defer_editor_update(path);
        }
    }

    /// Whether `path` has a deferred editor update not yet flushed to this compiler.
    pub(crate) fn has_deferred_editor_update(&self, path: &str) -> bool {
        self.session.pending_editor_paths.lock().is_ok_and(|paths| {
            paths
                .iter()
                .any(|held| paths::native_paths_equal(held, path))
        })
    }

    /// Hand the owed buffers over under the transport lock before semantic
    /// work, one path at a time: a path whose hand-over fails stays owed, and
    /// so does every path not yet reached (`handOver`, `failedHandOver`). A
    /// closed file that exists but cannot be read stays owed too.
    pub(super) async fn reconcile_editor_updates(
        &self,
        connection: &mut Option<FramedTransport>,
    ) -> Result<()> {
        let mut unread = Vec::new();
        let mut handed = Ok(());
        while handed.is_ok()
            && let Some(path) = self.session.next_editor_path()?
        {
            match self.reconcile_editor_path(connection, path.clone()).await {
                Ok(true) => {}
                Ok(false) => unread.push(path),
                Err(error) => {
                    unread.push(path);
                    handed = Err(error);
                }
            }
        }
        self.owe(&unread);
        handed
    }

    /// Apply the latest buffer, or hand a closed document back to disk. False
    /// when the closed file's text cannot be read now.
    async fn reconcile_editor_path(
        &self,
        connection: &mut Option<FramedTransport>,
        file_path: String,
    ) -> Result<bool> {
        let (method, text) = match self.host.vfs.get_content_for_path_canonical(&file_path) {
            Some(text) => ("textDocument/didChange", Ok(text)),
            None => ("textDocument/didClose", closed_text(&file_path)),
        };
        let Ok(new_text) = text else { return Ok(false) };
        let overlay = SidecarDidChangeReq {
            file_path,
            new_text,
        };
        self.replay_overlay(connection, method, &overlay).await?;
        self.buffer_handed_over();
        Ok(true)
    }
}

/// The text a closed document hands back to disk. A file that is gone holds
/// none, and the compiler must still drop the buffer it kept for it (#753);
/// any other failure is the caller's to report, so nothing is blanked by a
/// file that is only locked.
pub(crate) fn closed_text(path: &str) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        read => read,
    }
}
