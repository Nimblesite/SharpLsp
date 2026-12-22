//! Keeps every shown result true to the files it is about: an edit retires each report
//! that rests on the file, whichever file that is, a save checks them again, and a result
//! read from disk never stands for a buffer that says something else.
//! Implements [VERIFY-INVARIANTS-SOUNDNESS] and [VERIFY-ARCHITECTURE-LSP].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use lsp_server::{Message, Notification};
use lsp_types::{DidChangeWatchedFilesParams, FileChangeType};
use lspkit_server::verify::VerificationService;
use lspkit_server::verify::wire::VerificationFileReport;
use tracing::warn;

use super::{VerifyHost, document_path, is_proof_file, lsp};
use crate::host_state::Host;
use crate::paths;
use crate::verifiers::shares_project;

/// The host's own watcher saw files change that shown results rest on. It has the shape of
/// `workspace/didChangeWatchedFiles`, and is no compiler's business.
pub const PROOF_FILES_CHANGED: &str = "sharplsp/proofFilesChanged";

/// What a change of `path` on disk, of LSP kind `typ`, is to the shown results: nothing, a
/// change of a file they rest on, or the end of every reported file that went with it.
pub fn proof_changes(state: &Host, path: &Path, typ: i32) -> Vec<(PathBuf, i32)> {
    let deleted = 3;
    if path.exists() {
        let matters = !reports_resting_on(state, path).is_empty();
        return matters
            .then(|| (path.to_path_buf(), typ))
            .into_iter()
            .collect();
    }
    let path = paths::real_path_of_missing(path).unwrap_or_else(|| path.to_path_buf());
    let gone = |file: &PathBuf| paths::relative_to(file, &path).is_some() && !file.exists();
    let mut found: BTreeSet<PathBuf> = reported(state, |file| {
        Some(PathBuf::from(&file.file_path)).filter(gone)
    });
    if !reports_resting_on(state, &path).is_empty() {
        let _ = found.insert(path);
    }
    found.into_iter().map(|file| (file, deleted)).collect()
}

impl VerifyHost {
    /// Follow a document or file notification; others are ignored.
    pub fn observe(
        &mut self,
        notif: &Notification,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) {
        if ["workspace/didChangeWatchedFiles", PROOF_FILES_CHANGED].contains(&&*notif.method) {
            self.files_changed(notif, runtime, sender);
            return;
        }
        let Some(path) = document_path(&notif.params) else {
            return;
        };
        match notif.method.as_str() {
            "textDocument/didChange" => self.retire(&self.resting_on(&path)),
            "textDocument/didClose" => self.closed(&path, sender),
            "textDocument/didSave" => self.recheck(self.resting_on(&path), runtime),
            _ => {}
        }
    }

    /// The files whose reports an edit to `path` can change, and `path` itself when it is
    /// a proof, reported on or not: its first check may still be running.
    fn resting_on(&self, path: &Path) -> BTreeSet<PathBuf> {
        let mut found = reports_resting_on(&self.state, path);
        if is_proof_file(path) && self.service.file_report(path).is_none() {
            let _ = found.insert(path.to_path_buf());
        }
        found
    }

    /// Retire the reports on `files`.
    fn retire(&self, files: &BTreeSet<PathBuf>) {
        let _generation = self
            .service
            .on_documents_changed(files.iter().map(PathBuf::as_path));
    }

    /// Check `files` again when `verify_on_save` is set.
    fn recheck(&mut self, files: BTreeSet<PathBuf>, runtime: &tokio::runtime::Runtime) {
        if self.verify_on_save {
            self.rechecks
                .start(files, &self.service, &self.installer, &self.state, runtime);
        }
    }

    /// A closed document keeps its results, unless closing threw edits away or the file is
    /// gone.
    fn closed(&self, path: &Path, sender: &crossbeam_channel::Sender<Message>) {
        if !path.is_file() {
            self.forget(path, sender);
        } else if unsaved(&self.state, path) {
            self.retire(&reports_resting_on(&self.state, path));
        }
    }

    /// Files changed outside the editor. An open document's changes arrive as edits and
    /// saves, so its own save is not counted twice.
    fn files_changed(
        &mut self,
        notif: &Notification,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) {
        let params = serde_json::from_value::<DidChangeWatchedFilesParams>(notif.params.clone());
        let Ok(params) = params.inspect_err(|error| warn!(%error, "file changes unreadable"))
        else {
            return;
        };
        let mut stale = BTreeSet::new();
        for change in params.changes {
            let path = paths::uri_to_path(change.uri.as_str()).map(PathBuf::from);
            let Ok(path) = path.inspect_err(|error| warn!(%error, "changed file unreadable"))
            else {
                continue;
            };
            if change.typ == FileChangeType::DELETED {
                self.forget(&path, sender);
            }
            if self.state.vfs.get_content(&change.uri).is_none() {
                stale.append(&mut reports_resting_on(&self.state, &path));
            }
        }
        self.retire(&stale);
        self.recheck(stale, runtime);
    }

    /// Drop the report on a file that no longer exists, and the diagnostics shown for it.
    fn forget(&self, path: &Path, sender: &crossbeam_channel::Sender<Message>) {
        // Reports are keyed by real path, which a deleted file only has through its folder.
        let real = paths::real_path_of_missing(path);
        let mut spellings = [Some(path.to_path_buf()), real].into_iter().flatten();
        let Some(known) = spellings.find(|path| self.service.file_report(path).is_some()) else {
            return;
        };
        self.service.forget_document(&known);
        let uri = paths::native_path_to_uri(path).ok();
        let cleared = uri
            .filter(|_| is_proof_file(path))
            .map(|uri| lsp::clearance(&uri));
        if cleared.is_some_and(|message| sender.send(message).is_err()) {
            warn!("verify diagnostics clear dropped: connection closed");
        }
    }
}

/// Retire every report that rests on a document whose buffer differs from its file: the
/// systems read files, so a result says nothing about unsaved text. `checked` was checked
/// as its buffer reads.
pub fn retire_unsaved(service: &VerificationService, state: &Host, checked: Option<&Path>) {
    let open: Vec<PathBuf> = state
        .vfs
        .iter()
        .filter_map(|document| paths::uri_to_path(document.key().as_str()).ok())
        .map(PathBuf::from)
        .collect();
    let mut retired = BTreeSet::new();
    for path in open {
        let mut files = reports_resting_on(state, &path);
        files.retain(|file| Some(file.as_path()) != checked);
        if !files.is_empty() && unsaved(state, &path) {
            retired.append(&mut files);
        }
    }
    let _generation = service.on_documents_changed(retired.iter().map(PathBuf::as_path));
}

/// Whether the editor holds other text for `path` than the disk does.
fn unsaved(state: &Host, path: &Path) -> bool {
    let buffer = state.vfs.get_content_for_path(&path.to_string_lossy());
    buffer.is_some_and(|text| std::fs::read_to_string(path).ok() != Some(text))
}

/// The reported files whose results rest on `path`.
fn reports_resting_on(state: &Host, path: &Path) -> BTreeSet<PathBuf> {
    if state.verification.read(Option::is_none) {
        return BTreeSet::new();
    }
    let spelt = path.to_string_lossy();
    let real = paths::canonical_path(&spelt);
    let keys =
        [Some(spelt.into_owned()), real].map(|path| path.as_deref().map(paths::native_path_key));
    let is_it = |file: &str| {
        let key = paths::native_path_key(file);
        keys.iter().flatten().any(|wanted| *wanted == key)
    };
    reported(state, |file| {
        let proof = Path::new(&file.file_path);
        (names(file, &is_it) || shares_project(proof, path)).then(|| proof.to_path_buf())
    })
}

/// What `pick` takes from each reported file.
fn reported(
    state: &Host,
    pick: impl Fn(&VerificationFileReport) -> Option<PathBuf>,
) -> BTreeSet<PathBuf> {
    state.verification.read(|report| {
        let files = report.iter().flat_map(|report| &report.files);
        files.filter_map(pick).collect()
    })
}

/// Whether `report` says anything about a file that `is_it`.
fn names(report: &VerificationFileReport, is_it: &impl Fn(&str) -> bool) -> bool {
    let uncovered = report
        .coverage
        .iter()
        .flat_map(|coverage| &coverage.unproved_symbols);
    is_it(&report.file_path)
        || report.obligations.iter().any(|row| {
            let bridge = row.bridge.as_ref();
            is_it(&row.file_path) || bridge.is_some_and(|link| is_it(&link.source_file))
        })
        || uncovered.into_iter().any(|place| is_it(&place.file_path))
}

#[cfg(test)]
#[path = "verify_lifecycle_tests.rs"]
mod tests;
