//! What a compiler's last open ran with, so a change is told apart from another
//! announcement of a file that open already consumed. [DIAG-LSP-REFRESH] (#660, #743)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::document_kind::Engine;
use crate::paths;
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::LangId;

/// The inputs on disk when an open completed.
#[derive(Default)]
pub(crate) struct OpenedInputs {
    /// Project and configuration files, with path and content hash.
    files: HashMap<String, (PathBuf, u64)>,
    /// Sources inside its projects that the compiler did not load.
    left_out: HashSet<String>,
}

impl OpenedInputs {
    /// The content hash the open read `path` with, if it read it.
    pub(super) fn hash(&self, path: &str) -> Option<u64> {
        self.files
            .get(&paths::comparison_key(path))
            .map(|(_, hash)| *hash)
    }

    /// Whether the open found the source at `path` and compiled it into nothing.
    pub(super) fn left_out(&self, path: &str) -> bool {
        self.left_out.contains(&paths::comparison_key(path))
    }

    /// The recorded project and configuration files.
    pub(super) fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.values().map(|(path, _)| path)
    }

    /// Whether every recorded file still exists with its exact opened content.
    pub(crate) fn unchanged(&self) -> bool {
        self.files
            .values()
            .all(|(path, hash)| fingerprint(path) == Some(*hash))
    }
}

/// Record what the open of `target` that began at `started` just read: every
/// project file of the graph it loaded, the solution or projects it opened, the
/// configuration around each project, and the sources it left out.
pub(crate) async fn read_inputs(
    sidecar: &SidecarManager,
    target: &str,
    folder_projects: Option<&BTreeMap<String, PathBuf>>,
    started: Option<SystemTime>,
) -> OpenedInputs {
    let documents = match super::engine_documents_holding_workspace(sidecar).await {
        Ok(documents) => documents,
        Err(error) => {
            tracing::warn!(%error, "Opened inputs not recorded; every watched input reloads");
            return OpenedInputs::default();
        }
    };
    let projects = project_directories(&documents);
    let files = documents
        .iter()
        .map(|document| PathBuf::from(&document.project_path))
        .chain([PathBuf::from(target)])
        .chain(own_projects(sidecar, folder_projects))
        .chain(paths::project_configuration(&projects));
    OpenedInputs {
        files: fingerprints(files),
        left_out: left_out_sources(&documents, &projects, started),
    }
}

/// The folder's solutions and the projects of this compiler's language: another
/// language's project is no input of its open.
fn own_projects(
    sidecar: &SidecarManager,
    folder_projects: Option<&BTreeMap<String, PathBuf>>,
) -> Vec<PathBuf> {
    let own = match sidecar.language() {
        Some(LangId::FSharp) => Engine::FSharp,
        _ => Engine::CSharp,
    };
    folder_projects
        .into_iter()
        .flat_map(BTreeMap::values)
        .filter(|path| Engine::of_language(path).is_none_or(|engine| engine == own))
        .cloned()
        .collect()
}

/// Each distinct readable file of `files` by comparison key, hashed once.
fn fingerprints(files: impl Iterator<Item = PathBuf>) -> HashMap<String, (PathBuf, u64)> {
    let distinct: HashMap<_, _> = files
        .map(|path| (paths::comparison_key(&path.to_string_lossy()), path))
        .collect();
    distinct
        .into_iter()
        .filter_map(|(key, path)| fingerprint(&path).map(|hash| (key, (path, hash))))
        .collect()
}

/// Sources inside `projects` the compiler did not load. One that may have arrived
/// while the open ran is not recorded, so its event still reloads.
fn left_out_sources(
    documents: &[super::DiagnosticDocument],
    projects: &[String],
    started: Option<SystemTime>,
) -> HashSet<String> {
    let loaded: HashSet<_> = documents
        .iter()
        .map(|document| paths::comparison_key(&document.file_path))
        .collect();
    paths::minimal_watch_roots(projects.iter().map(PathBuf::from))
        .values()
        .flat_map(|root| {
            let mut sources = Vec::new();
            crate::source_walk::collect_files(
                root,
                |file| paths::is_diagnostic_source(file),
                &mut sources,
            );
            sources
                .into_iter()
                .map(|source| (paths::comparison_key(&source), source))
                .filter(|(key, _)| !loaded.contains(key))
                .filter(|(_, source)| !arrived_after(Path::new(source), root, started))
                .map(|(key, _)| key)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Whether `source`, or a directory holding it up to `root`, changed after `started`.
fn arrived_after(source: &Path, root: &Path, started: Option<SystemTime>) -> bool {
    source
        .ancestors()
        .take_while(|path| path.starts_with(root))
        .any(|path| written_after(path, started))
}

/// The distinct directories of the projects `documents` belong to.
pub(super) fn project_directories(documents: &[super::DiagnosticDocument]) -> Vec<String> {
    let mut directories: Vec<String> = documents
        .iter()
        .filter_map(|document| paths::directory_of(&document.project_path))
        .map(|directory| directory.to_string_lossy().into_owned())
        .collect();
    directories.sort();
    directories.dedup();
    directories
}

/// Whether `path` changed after `settled`: restore outputs written before the
/// compiler's latest open completed were consumed by that open's own restore.
/// An unreadable time, a removed file, counts as changed.
pub(super) fn written_after(path: impl AsRef<Path>, settled: Option<SystemTime>) -> bool {
    let modified = std::fs::metadata(path).and_then(|metadata| metadata.modified());
    match (modified, settled) {
        (Ok(modified), Some(settled)) => modified > settled,
        _ => true,
    }
}

/// Like [`written_after`], but treats a missing optional file (`NotFound`) as
/// unchanged in a single `metadata()` call without a prior `exists()` stat (#694).
pub(super) fn existing_written_after(path: impl AsRef<Path>, settled: Option<SystemTime>) -> bool {
    match std::fs::metadata(path) {
        Ok(metadata) => match (metadata.modified(), settled) {
            (Ok(modified), Some(settled)) => modified > settled,
            _ => true,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

/// The content of `path` as a hash, or `None` when it cannot be read.
pub(super) fn fingerprint(path: impl AsRef<Path>) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}
