//! The checks saves start in the background. A save replaces the check it outdates, tool
//! processes included, and one save checks its files one after another: however fast
//! files are saved, each is being checked at most once.
//! Implements [VERIFY-ARCHITECTURE-LSP].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lspkit_server::verify::wire::VerifyFileParams;
use lspkit_server::verify::{VerificationService, VerifyError};
use tokio::task::JoinHandle;
use tracing::warn;

use super::lifecycle::retire_unsaved;
use crate::host_state::Host;
use crate::signal::Signal;
use crate::verifiers::install::Installer;

/// The checks still running.
#[derive(Default)]
pub struct Rechecks(Vec<Batch>);

/// The files one save checks.
struct Batch {
    /// Those not checked yet.
    left: Arc<Signal<BTreeSet<PathBuf>>>,
    /// The task checking them; aborting it kills the tool it is running.
    task: JoinHandle<()>,
}

impl Rechecks {
    /// Check `files`, taking over from every running check of one of them.
    pub fn start(
        &mut self,
        mut files: BTreeSet<PathBuf>,
        service: &Arc<VerificationService>,
        installer: &Arc<Installer>,
        state: &Host,
        runtime: &tokio::runtime::Runtime,
    ) {
        self.0.retain(|batch| {
            let outdated = batch.left.read(|left| !left.is_disjoint(&files));
            if outdated {
                batch.task.abort();
                files.append(&mut batch.left.set(BTreeSet::new()));
            }
            !outdated && !batch.task.is_finished()
        });
        if files.is_empty() {
            return;
        }
        let left = Arc::new(Signal::new(files.clone()));
        let tools = (Arc::clone(service), Arc::clone(installer));
        let work = check(files, Arc::clone(&left), tools, state.clone());
        let task = runtime.spawn(work);
        self.0.push(Batch { left, task });
    }
}

/// Check `files` in turn, each leaving `left` when it is done; those no system handles are
/// ignored.
async fn check(
    files: BTreeSet<PathBuf>,
    left: Arc<Signal<BTreeSet<PathBuf>>>,
    (service, installer): (Arc<VerificationService>, Arc<Installer>),
    state: Host,
) {
    for file in files {
        match service.verify_file(&on_disk(&file)).await {
            Ok(_) => retire_unsaved(&service, &state, None),
            Err(VerifyError::VerifierNotFound(_)) => {}
            Err(error) => warn!(%error, "verify on save failed"),
        }
        installer.tell(false);
        let _ = left.update(|left| left.remove(&file));
    }
}

/// The request to verify `file` as it is on disk.
pub fn on_disk(file: &Path) -> VerifyFileParams {
    VerifyFileParams {
        file_path: file.to_string_lossy().into_owned(),
        verifier_id: None,
        content: None,
        fuel: None,
        timeout_secs: None,
        generate_tests: None,
    }
}

#[cfg(test)]
#[path = "verify_rechecks_tests.rs"]
mod tests;
