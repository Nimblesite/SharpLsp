//! After a workspace opens, the F# compiler warms every project's check as
//! background work, so the user's first solution-wide query (references,
//! rename, lens counts) answers warm instead of paying a full check (#513).
//! One request warms one project, so diagnostics interleave between them. An
//! interactive request preempts the request in flight like any background
//! work; the walk retries that project after a pause, from the checks the
//! compiler already holds. A newer open abandons the walk for its own. An
//! edit leaves the readers of the edited project answering from their last
//! check (#314), so once edits settle the walk runs again, and its end asks
//! the editor for its lenses again.
//! Implements [SHARPLSP-FEATURES-WARM-UP].
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use lspkit::sidecar::cancellation::RequestCancelled;
use tokio::sync::watch;
use tracing::{info, warn};

use super::{CompilerEvent, SidecarManager};
use crate::tree_sitter_parse::LangId;

/// The compiler request that warms one project's check.
pub(crate) const WARM_UP: &str = "workspace/warm";

/// The first pause after a preemption; each further one doubles it.
const FIRST_PAUSE: Duration = Duration::from_millis(500);

/// The longest pause between preempted attempts.
const LONGEST_PAUSE: Duration = Duration::from_secs(8);

/// How long the edits must rest before the walk warms the workspace again:
/// a walk after an edit re-checks what the edit invalidated, 13 to 16 s of
/// processor time on this repository's own F# projects, so an ordinary pause in
/// typing must not start one.
pub(crate) const SETTLE: Duration = Duration::from_secs(30);

/// What the compiler's checks must answer for: a walk serves exactly one.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Wanted {
    /// Bumped by every successful `workspace/open`.
    opened: u64,
    /// Bumped by every buffer the compiler is handed.
    edited: u64,
}

/// What the warm-up serves, and whether its task runs.
pub(super) struct WarmUp {
    /// The workspace and buffers the compiler holds now.
    wanted: watch::Sender<Wanted>,
    /// Set once the warm-up task runs, so each manager runs one.
    running: AtomicBool,
}

impl Default for WarmUp {
    fn default() -> Self {
        Self {
            wanted: watch::channel(Wanted::default()).0,
            running: AtomicBool::new(false),
        }
    }
}

impl SidecarManager {
    /// Record a completed `workspace/open`: the warm-up walks the new workspace.
    pub(crate) fn workspace_opened(&self) {
        self.warm_up.wanted.send_modify(|wanted| wanted.opened += 1);
    }

    /// Record a buffer the compiler was handed. F# readers of the edited
    /// project answer from their last check until something checks them again
    /// (#314), so the walk warms the workspace once the edits settle.
    pub(crate) fn buffer_handed_over(&self) {
        self.warm_up.wanted.send_modify(|wanted| wanted.edited += 1);
    }

    /// Warm each opened workspace's projects in the background, once per
    /// manager and only for the F# compiler; any other call returns at once.
    /// Edits must rest for `settle` before a walk follows them. A finished
    /// walk asks the editor for its lenses again when a buffer was handed
    /// over since the last time it asked, whichever walk that edit landed
    /// in: their counts may have come from readers not yet checked.
    pub async fn start_warm_up(self: Arc<Self>, settle: Duration) {
        if self.language != Some(LangId::FSharp)
            || self.warm_up.running.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let mut wanted = self.warm_up.wanted.subscribe();
        let mut refreshed = 0;
        loop {
            let walk = *wanted.borrow_and_update();
            let warm = walk.opened > 0 && self.warm(&wanted, walk).await;
            if warm && walk.edited != refreshed {
                self.lenses_stale();
                refreshed = walk.edited;
            }
            if !settled(&mut wanted, walk, settle).await {
                return;
            }
        }
    }

    /// Tell the host the walk an edit started is done.
    fn lenses_stale(&self) {
        if self.notifications_tx.send(CompilerEvent::Warm).is_err() {
            warn!(sidecar = %self.name, "Lens refresh after the warm-up not delivered");
        }
    }

    /// Warm `walk`'s projects one request at a time. True once every one is
    /// warm; false when a newer open or edit supersedes the walk, or the
    /// compiler fails otherwise.
    async fn warm(&self, wanted: &watch::Receiver<Wanted>, walk: Wanted) -> bool {
        let mut index = 0_usize;
        let mut pause = FIRST_PAUSE;
        while *wanted.borrow() == walk && !self.is_shutting_down() {
            match self.warm_one(index).await {
                Ok(total) if index + 1 >= total => {
                    info!(sidecar = %self.name, projects = total, "Compiler workspace warm");
                    return *wanted.borrow() == walk;
                }
                Ok(_) => (index, pause) = (index + 1, FIRST_PAUSE),
                Err(error) if error.is::<RequestCancelled>() => {
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
                Err(error) => {
                    warn!(sidecar = %self.name, error = %format!("{error:#}"), "Compiler warm-up stopped");
                    return false;
                }
            }
        }
        false
    }

    /// Warm the `index`-th project; the compiler answers with how many it holds.
    async fn warm_one(&self, index: usize) -> Result<usize> {
        let answer = self
            .request_cancellable(WARM_UP, rmp_serde::to_vec(&index)?, None)
            .await?;
        Ok(rmp_serde::from_slice(&answer)?)
    }
}

/// Wait until what the compiler holds differs from `walk`, then, unless a new
/// workspace opened, until the edits have rested for `settle`. False once
/// the manager is gone.
async fn settled(wanted: &mut watch::Receiver<Wanted>, walk: Wanted, settle: Duration) -> bool {
    if *wanted.borrow() == walk && wanted.changed().await.is_err() {
        return false;
    }
    while wanted.borrow_and_update().opened == walk.opened {
        match tokio::time::timeout(settle, wanted.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_closed)) => return false,
            Err(_rested) => return true,
        }
    }
    true
}
