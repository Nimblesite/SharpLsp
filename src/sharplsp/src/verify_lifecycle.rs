//! Keeps every shown result true to the files it is about: an edit retires each report
//! that rests on the file, whichever file that is, a save checks them again, and a result
//! read from disk never stands for a buffer that says something else.
//! Implements [VERIFY-INVARIANTS-SOUNDNESS] and [VERIFY-ARCHITECTURE-LSP].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use lsp_server::{Message, Notification};
use lsp_types::{DidChangeWatchedFilesParams, FileChangeType};
use lspkit_server::verify::wire::{VerificationFileReport, VerifyFileParams};
use lspkit_server::verify::{VerificationService, VerifyError};
use tracing::warn;

use super::{Arc, VerifyHost, document_path, is_proof_file, lsp};
use crate::host_state::Host;
use crate::paths;
use crate::verifiers::shares_project;

impl VerifyHost {
    /// Follow a document or file notification; others are ignored.
    pub fn observe(
        &self,
        notif: &Notification,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) {
        if notif.method == "workspace/didChangeWatchedFiles" {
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
        for file in files {
            let _generation = self.service.on_document_changed(file);
        }
    }

    /// Check `files` again when `verify_on_save` is set; those no system handles are
    /// ignored.
    fn recheck(&self, files: BTreeSet<PathBuf>, runtime: &tokio::runtime::Runtime) {
        if !self.verify_on_save {
            return;
        }
        for file in files {
            let (service, state) = (Arc::clone(&self.service), self.state.clone());
            drop(runtime.spawn(async move {
                match service.verify_file(&on_disk(&file)).await {
                    Ok(_) => retire_unsaved(&service, &state, None),
                    Err(VerifyError::VerifierNotFound(_)) => {}
                    Err(error) => warn!(%error, "verify on save failed"),
                }
            }));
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
        &self,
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
            let Ok(path) = paths::uri_to_path(change.uri.as_str()).map(PathBuf::from) else {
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
    for path in open.iter().filter(|path| unsaved(state, path)) {
        let files = reports_resting_on(state, path);
        for file in files.iter().filter(|file| Some(file.as_path()) != checked) {
            let _generation = service.on_document_changed(file);
        }
    }
}

/// Whether the editor holds other text for `path` than the disk does.
fn unsaved(state: &Host, path: &Path) -> bool {
    let buffer = state.vfs.get_content_for_path(&path.to_string_lossy());
    buffer.is_some_and(|text| std::fs::read_to_string(path).ok() != Some(text))
}

/// The reported files whose results rest on `path`.
fn reports_resting_on(state: &Host, path: &Path) -> BTreeSet<PathBuf> {
    let spelt = path.to_string_lossy();
    let real = paths::canonical_path(&spelt);
    let keys =
        [Some(spelt.into_owned()), real].map(|path| path.as_deref().map(paths::native_path_key));
    let is_it = |file: &str| {
        let key = paths::native_path_key(file);
        keys.iter().flatten().any(|wanted| *wanted == key)
    };
    state.verification.read(|report| {
        let files = report.iter().flat_map(|report| &report.files);
        files
            .filter(|file| names(file, &is_it) || shares_project(Path::new(&file.file_path), path))
            .map(|file| PathBuf::from(&file.file_path))
            .collect()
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

/// The request to verify `file` as it is on disk.
fn on_disk(file: &Path) -> VerifyFileParams {
    VerifyFileParams {
        file_path: file.to_string_lossy().into_owned(),
        verifier_id: None,
        content: None,
        fuel: None,
        timeout_secs: None,
        generate_tests: None,
    }
}
