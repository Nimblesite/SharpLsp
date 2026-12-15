//! Background compiler work never holds up the user. The compiler answers one
//! request at a time, and a cold code lens counts references across every
//! project, so a hover queued behind one waited for the whole count (#504). Every
//! other document request preempts the lenses queued or in flight on its
//! compiler before it waits its own turn: the user waits on it, or, for a
//! forwarded edit, the host's main loop does. The lens reads as cancelled, and
//! its handler asks the client for it again. Open-document diagnostic pulls
//! (`workspace/diagnostics`) also preempt in-flight lenses so post-edit red
//! squiggles never stall behind a re-requested lens (#692), while background
//! project scans (`workspace/diagnostics/project`) wait their turn.
//!
//! The warm-up of an opened workspace is speculative, so it yields further:
//! every request preempts it except the host's own polling and the walk itself.
//! A held file read in a warm-up must never stall a solution switch or a
//! diagnostic pull (#513).
//!
//! The explorer read-ahead before a load is speculative too: every request
//! that waits on the load preempts it, so a held file read in the read-ahead
//! never stalls a solution switch. [PERF-PROGRESSIVE-LOAD]
//! Implements [SHARPLSP-FEATURES-CODE-LENS] and [SHARPLSP-FEATURES-WARM-UP].
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use lspkit_server::CancellationToken;
use tracing::debug;

use super::recovery::workspace_independent;
use super::warm_up::WARM_UP;

/// The explorer read-ahead's registration: its requests carry other methods.
pub(crate) const READ_AHEAD: &str = "explorer/readAhead";

/// Requests nobody waits on, which interactive `textDocument/*` requests
/// preempt (#504, #513, #681).
const BACKGROUND: &[&str] = &[
    "textDocument/codeLens",
    WARM_UP,
    READ_AHEAD,
    "workspace/diagnostics",
    "workspace/diagnostics/project",
];

/// Diagnostic queries that yield to explicit user gestures and document edits,
/// never to passive editor decorations (`documentHighlight`, `semanticTokens`,
/// `inlayHint`, `codeAction`) that fire automatically after every edit (#681).
const DIAGNOSTICS: &[&str] = &["workspace/diagnostics", "workspace/diagnostics/project"];

/// Explicit user gestures and document edits that preempt in-flight diagnostics.
const PREEMPTS_DIAGNOSTICS: &[&str] = &[
    "textDocument/didOpen",
    "textDocument/didChange",
    "textDocument/didClose",
    "textDocument/hover",
    "textDocument/completion",
    "completionItem/resolve",
    "textDocument/signatureHelp",
    "textDocument/definition",
    "textDocument/typeDefinition",
    "textDocument/declaration",
    "textDocument/implementation",
    "textDocument/references",
    "textDocument/prepareRename",
    "textDocument/rename",
];

/// Requests the host sends on its own schedule: they never preempt a warm-up,
/// which would otherwise never finish.
const POLLING: &[&str] = &["workspace/diagnostics/documents", "ping"];

/// Whether `method` preempts the background request `background`.
pub(super) fn preempts(method: &str, background: &str) -> bool {
    let speculative = [WARM_UP, READ_AHEAD].contains(&method) || POLLING.contains(&method);
    if background == WARM_UP {
        !speculative
    } else if background == READ_AHEAD {
        !speculative && !workspace_independent(method)
    } else if DIAGNOSTICS.contains(&background) {
        PREEMPTS_DIAGNOSTICS.contains(&method)
    } else {
        method == "workspace/diagnostics"
            || (method.starts_with("textDocument/") && !BACKGROUND.contains(&method))
    }
}

/// One background request in flight or queued: its method and its token.
type Running = (u64, &'static str, CancellationToken);

/// The background requests an interactive one may cancel.
#[derive(Default)]
pub(super) struct Preemption {
    /// Every background request queued or in flight, by registration.
    running: Mutex<Vec<Running>>,
    /// The next registration.
    next: AtomicU64,
}

/// One background request's registration, released when it is dropped.
pub(super) struct Background<'a> {
    /// The registry it is held in.
    owner: &'a Preemption,
    /// Its registration.
    id: u64,
    /// Cancelled with the caller's token, or by a preemption.
    pub(super) token: CancellationToken,
}

impl Preemption {
    /// Register `method` when it is background work. Its token is cancelled
    /// with `caller`'s, or when a request it yields to preempts it.
    pub(super) fn begin(
        &self,
        method: &str,
        caller: Option<&CancellationToken>,
    ) -> Option<Background<'_>> {
        let kind = BACKGROUND.iter().copied().find(|each| *each == method)?;
        let token = caller.map_or_else(CancellationToken::new, CancellationToken::child_token);
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.with_running(|running| running.push((id, kind, token.clone())));
        Some(Background {
            owner: self,
            id,
            token,
        })
    }

    /// Cancel every background request that `method` preempts.
    pub(super) fn preempt_for(&self, method: &str) {
        let preempted = self.with_running(|running| {
            let (yielding, kept) = std::mem::take(running)
                .into_iter()
                .partition(|(_, background, _)| preempts(method, background));
            *running = kept;
            yielding
        });
        for (_, _, token) in &preempted {
            token.cancel();
        }
        if !preempted.is_empty() {
            debug!(
                method,
                count = preempted.len(),
                "Background compiler work preempted"
            );
        }
    }

    /// Cancel every background request: the compiler is stopping, and nothing
    /// nobody waits on may keep it from being asked to. [SIDECAR-SHUTDOWN-PROTOCOL]
    pub(super) fn preempt_all(&self) {
        for (_, _, token) in self.with_running(std::mem::take) {
            token.cancel();
        }
    }

    /// The registry, still usable after a panic elsewhere left its lock poisoned.
    fn with_running<T>(&self, change: impl FnOnce(&mut Vec<Running>) -> T) -> T {
        change(&mut self.running.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Drop for Background<'_> {
    fn drop(&mut self) {
        let id = self.id;
        self.owner
            .with_running(|running| running.retain(|(each, _, _)| *each != id));
    }
}

/// One compiler, and the token its requests give up with. A read-ahead hands this
/// on, so every request it makes yields with it, whatever method each carries.
#[derive(Clone, Copy)]
pub(crate) struct Asking<'a> {
    /// The compiler asked.
    sidecar: &'a super::SidecarManager,
    /// Cancelled when nobody wants the answers any more.
    cancel: Option<&'a CancellationToken>,
}

impl Asking<'_> {
    /// [`super::SidecarManager::request`], given up with this asking's token.
    pub(crate) async fn request(self, method: &str, payload: Vec<u8>) -> anyhow::Result<Vec<u8>> {
        self.sidecar
            .request_cancellable(method, payload, self.cancel)
            .await
    }
}

impl std::ops::Deref for Asking<'_> {
    type Target = super::SidecarManager;

    fn deref(&self) -> &super::SidecarManager {
        self.sidecar
    }
}

/// A running read-ahead of one compiler.
pub(crate) struct ReadAhead<'a> {
    /// The compiler read ahead of its load.
    sidecar: &'a super::SidecarManager,
    /// Cancelled when a request preempts the read-ahead.
    token: CancellationToken,
}

impl ReadAhead<'_> {
    /// The compiler, asked as part of this read-ahead.
    pub(crate) const fn asking(&self) -> Asking<'_> {
        Asking {
            sidecar: self.sidecar,
            cancel: Some(&self.token),
        }
    }
}

impl super::SidecarManager {
    /// This compiler, asked by someone who waits for the answer.
    pub(crate) const fn asking(&self) -> Asking<'_> {
        Asking {
            sidecar: self,
            cancel: None,
        }
    }

    /// Run `work` as the explorer read-ahead: background work that every
    /// request waiting on the load preempts. [PERF-PROGRESSIVE-LOAD]
    pub(crate) async fn read_ahead<'a, T, F: Future<Output = T>>(
        &'a self,
        work: impl FnOnce(ReadAhead<'a>) -> F,
    ) -> T {
        let registration = self.preemption.begin(READ_AHEAD, None);
        let token = registration
            .as_ref()
            .map_or_else(CancellationToken::new, |work| work.token.clone());
        work(ReadAhead {
            sidecar: self,
            token,
        })
        .await
    }
}
