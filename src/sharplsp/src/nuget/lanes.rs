//! One restore at a time per project directory. `dotnet list package` restores
//! implicitly, so a listing that overlaps the background restore an install or
//! uninstall started runs two restores against the same `obj/`, and the
//! listing fails (GitHub #516). Every restore the host runs, background or a
//! listing's, takes its directory's lane first. Either order answers with the
//! mutated project, because the edit lands before both. [NUGET-REQUESTS-INSTALLED]

use std::sync::Arc;

use anyhow::{Result, anyhow};
use tokio::sync::{MutexGuard, RwLock, RwLockWriteGuard};

use crate::host_state::Host;

/// The lane one directory's restores take in turn.
pub type Lane = Arc<tokio::sync::Mutex<()>>;

/// A package restore's turn: its directory's lane, then exclusive of workspace
/// opens. The lane comes first: a scan may hold it for a slow `dotnet list`, and
/// a writer queued meanwhile would block every new open. [PKG-VULN-DIAG]
pub(super) async fn package_restore_turn<'a>(
    lane: &'a Lane,
    workspace_restores: &'a RwLock<()>,
) -> (MutexGuard<'a, ()>, RwLockWriteGuard<'a, ()>) {
    let restoring = lane.lock().await;
    (restoring, workspace_restores.write().await)
}

/// The lane serialising every host restore of the directory holding `target`.
/// Lanes no restore holds are dropped first, so the map never outlives the
/// restores in flight.
pub fn lane(host: &Host, target: &str) -> Result<Lane> {
    let key = crate::paths::directory_key(target)
        .ok_or_else(|| anyhow!("no directory holds {target}"))?;
    Ok(host.nuget.lanes.update(|lanes| {
        lanes.retain(|_, held| Arc::strong_count(held) > 1);
        Arc::clone(lanes.entry(key).or_default())
    }))
}

/// The end of one project-file write: it resolves when that write is done.
pub type Turn = tokio::sync::oneshot::Receiver<()>;

/// A place in the one queue of project-file writes (package installs,
/// compile-item edits, added references) and hot reload steps. The input loop
/// takes it in arrival order before the write leaves the loop, so two edits of
/// one project reach the compiler in the order the user made them. Modelled in
/// `src/proofs/WriteQueue.lean` (`writesRunInArrivalOrder`, `oneWriteAtATime`,
/// `neverStalls`, `arrivingNeverWaits`). [SHARPLSP-ARCHITECTURE-ROUTING]
pub struct WriteTurn {
    /// The write queued before this one, if any still runs.
    before: Option<Turn>,
    /// Dropped when this write is done, which starts the next.
    done: tokio::sync::oneshot::Sender<()>,
}

/// Queue a project-file write behind every write queued before it.
pub fn queue_write(host: &Host) -> WriteTurn {
    let (done, next) = tokio::sync::oneshot::channel();
    let before = host.nuget.writes.update(|last| last.replace(next));
    WriteTurn { before, done }
}

impl WriteTurn {
    /// Wait on a worker thread for the write queued before this one; the
    /// returned hold starts the next write when dropped.
    pub fn wait(self) -> tokio::sync::oneshot::Sender<()> {
        if let Some(before) = self.before {
            // A write that ended without a word still ended.
            let _ended = before.blocking_recv();
        }
        self.done
    }
}

#[cfg(test)]
#[path = "lanes_tests.rs"]
mod tests;
