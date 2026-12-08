//! Which compilers a watched-file batch concerns: only those whose loaded graph
//! a touched path belongs to, so a project no compiler loaded never reloads one.
//! [DIAG-LSP-REFRESH] [DIAG-ARCHITECTURE-SCOPE] [DIAG-RESTORE]

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::Result;
use lsp_types::{FileChangeType, FileEvent};

use crate::paths;
use crate::sidecar::manager::SidecarManager;

/// The project-file kinds each compiler loads, in sidecar order: C#, then F#.
const KINDS: [&[&str]; 2] = [&["csproj", "sln", "slnx"], &["fsproj", "sln", "slnx"]];

/// How a touched path can concern a compiler.
enum Touched {
    /// A project or solution file.
    Graph(String),
    /// Inherited or imported build and analyzer configuration.
    Config(String),
    /// An SDK restore output, judged by when it was written.
    Output(String),
    /// A source added or removed.
    Moved(String),
    /// A source edited in place.
    Edited(String),
    /// A removed path that is no input itself: a folder moved or deleted whole. (#637)
    Vanished(String),
}

/// Which compilers `changes` concern; a rescan concerns those whose inputs changed.
pub(super) async fn concerned(
    rescan: bool,
    changes: &[FileEvent],
    sidecars: [Option<&Arc<SidecarManager>>; 2],
) -> Result<[bool; 2]> {
    if rescan {
        return rescanned(sidecars).await;
    }
    let touched = classify(changes)?;
    let mut concerned = [false; 2];
    for ((flag, sidecar), kinds) in concerned.iter_mut().zip(sidecars).zip(KINDS) {
        if let Some(sidecar) = sidecar.filter(|_| !touched.is_empty()) {
            let graph = LoadedGraph::of(sidecar, kinds).await?;
            *flag = touched.iter().any(|path| graph.concerns(path));
        }
    }
    Ok(concerned)
}

/// A rescan reports lost native events, not changed inputs: build churn under
/// `target/` raises one constantly. A compiler reloads only when what it loaded
/// changed on disk after its last open, so a reload never re-restores an
/// unchanged workspace. [DIAG-LSP-REFRESH] [SIDECAR-PROCESS-MEMORY] (#566)
async fn rescanned(sidecars: [Option<&Arc<SidecarManager>>; 2]) -> Result<[bool; 2]> {
    let mut concerned = [false; 2];
    for ((flag, sidecar), kinds) in concerned.iter_mut().zip(sidecars).zip(KINDS) {
        if let Some(sidecar) = sidecar {
            *flag = LoadedGraph::of(sidecar, kinds).await?.changed_since_open();
        }
    }
    Ok(concerned)
}

/// The touched paths that can alter a compiler's inputs.
fn classify(changes: &[FileEvent]) -> Result<Vec<Touched>> {
    changes
        .iter()
        .filter_map(|change| touched(change).transpose())
        .collect()
}

/// What one touched path is to a compiler, if anything.
fn touched(change: &FileEvent) -> Result<Option<Touched>> {
    let path = paths::uri_to_path(change.uri.as_str())?;
    let source = paths::is_user_diagnostic_source(&path);
    Ok(if paths::diagnostic_restore_output(&path) {
        Some(Touched::Output(path))
    } else if paths::is_project_graph_file(&path) {
        Some(Touched::Graph(path))
    } else if paths::diagnostic_requires_reload(&path) {
        Some(Touched::Config(path))
    } else if source && change.typ == FileChangeType::CHANGED {
        Some(Touched::Edited(path))
    } else if source {
        Some(Touched::Moved(path))
    } else if change.typ == FileChangeType::DELETED {
        Some(Touched::Vanished(path))
    } else {
        None
    })
}

/// What one compiler has loaded: enough to tell whether a path concerns it.
struct LoadedGraph {
    /// Directories of the projects it loaded.
    projects: Vec<String>,
    /// Comparison keys of every source and project file it knows.
    inputs: HashSet<String>,
    /// Those sources and project files as the compiler reported them.
    files: Vec<String>,
    /// The workspace it opened; a folder discovers new projects beneath it.
    target: Option<String>,
    /// When its last open began.
    started: Option<SystemTime>,
    /// The project and configuration files that open read, with path and content hash.
    read: HashMap<String, (std::path::PathBuf, u64)>,
    /// When its last open completed.
    settled: Option<SystemTime>,
    /// The project-file kinds its language loads.
    kinds: &'static [&'static str],
}

impl LoadedGraph {
    /// Read once any open in progress completes, so it is the graph it loaded.
    async fn of(sidecar: &SidecarManager, kinds: &'static [&'static str]) -> Result<Self> {
        let (target, started, settled, read) = {
            let opened = sidecar.lock_workspace().await;
            let read = opened.read.clone();
            (opened.target.clone(), opened.started, opened.settled, read)
        };
        let documents = super::engine_documents(sidecar).await?;
        let files: Vec<String> = documents
            .iter()
            .flat_map(|document| [&document.file_path, &document.project_path])
            .cloned()
            .collect();
        Ok(Self {
            projects: project_directories(&documents),
            inputs: files
                .iter()
                .map(|path| paths::comparison_key(path))
                .collect(),
            files,
            target,
            started,
            read,
            settled,
            kinds,
        })
    }

    /// Whether `touched` can change what this compiler compiles. What the last
    /// open already read concerns it no more: an editor reports a freshly written
    /// solution's files after opening it, and a reload for them retired every
    /// offered code action (#660). A loaded source that still exists needs no
    /// reload, since closed-file sync hands over its text. Restore outputs count
    /// from when the open completed, since its own restore wrote them.
    fn concerns(&self, touched: &Touched) -> bool {
        match touched {
            Touched::Output(path) => self.owns_output(path) && written_after(path, self.settled),
            Touched::Vanished(path) => self.files.iter().any(|file| paths::path_within(path, file)),
            Touched::Graph(path) => self.loads_project_file(path) && self.unread(path),
            Touched::Config(path) => self.configures(path) && self.unread(path),
            Touched::Moved(path) => {
                self.contains(path) && !(self.knows(path) && paths::exists(path))
            }
            Touched::Edited(path) => self.contains(path) && !self.knows(path),
        }
    }

    /// Whether the project or configuration file at `path` differs from what the
    /// open read: other content, a write once the open began, or a file it never
    /// read. Content, not a timestamp, decides: a restored time hides no edit.
    fn unread(&self, path: &str) -> bool {
        self.read
            .get(&paths::comparison_key(path))
            .is_none_or(|(_, read)| {
                fingerprint(path) != Some(*read) || written_after(path, self.started)
            })
    }

    /// Whether the compiler loaded the source or project file at `path`.
    fn knows(&self, path: &str) -> bool {
        self.inputs.contains(&paths::comparison_key(path))
    }

    /// Whether configuration at `path` governs one of its projects.
    fn configures(&self, path: &str) -> bool {
        paths::directory_of(path).is_some_and(|directory| {
            let directory = directory.to_string_lossy();
            self.any_project(|project| paths::path_within(&directory, project))
        })
    }

    /// Whether `path` lies in one of its projects.
    fn contains(&self, path: &str) -> bool {
        self.any_project(|project| paths::path_within(project, path))
    }

    /// Whether `path` is the SDK output of a project it loaded.
    fn owns_output(&self, path: &str) -> bool {
        paths::output_owner(path).is_some_and(|owner| {
            self.any_project(|project| paths::native_paths_equal(project, &owner))
        })
    }

    /// Whether anything it opened or loaded changed after its last open: a source or
    /// project file, the directory holding one (a file added or removed beside it),
    /// configuration and restore assets around its projects, or the solution or folder
    /// it opened. A compiler that loaded nothing compares only what it opened: a
    /// reload on every rescan re-walked the folder without end (#153).
    fn changed_since_open(&self) -> bool {
        let directories = self.files.iter().filter_map(paths::directory_of);
        // Projects share every ancestor but their own directory: each ambient
        // path is checked once, however many projects inherit it. (#694)
        let ambient: BTreeSet<_> = self
            .projects
            .iter()
            .flat_map(|project| {
                paths::project_ambient_inputs(Path::new(project)).collect::<Vec<_>>()
            })
            .collect();
        let ambient = ambient.into_iter().filter(|path| path.exists());
        let opened = self
            .target
            .iter()
            .flat_map(|target| paths::opened_workspace_inputs(target, &self.files));
        self.files
            .iter()
            .any(|file| written_after(file, self.settled))
            || directories
                .chain(ambient)
                .chain(opened)
                .any(|path| written_after(&path, self.settled))
    }

    /// A project file of its language it loaded, its target, or one its folder discovers.
    fn loads_project_file(&self, path: &str) -> bool {
        paths::has_extension(path, self.kinds)
            && (self.inputs.contains(&paths::comparison_key(path))
                || self.target.as_deref().is_some_and(|target| {
                    paths::native_paths_equal(target, path)
                        || (paths::is_directory(target) && paths::path_within(target, path))
                }))
    }

    /// Whether one of its project directories satisfies `matches`.
    fn any_project(&self, matches: impl Fn(&str) -> bool) -> bool {
        self.projects.iter().any(|project| matches(project))
    }
}

/// The distinct directories of the projects `documents` belong to.
fn project_directories(documents: &[super::DiagnosticDocument]) -> Vec<String> {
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
fn written_after(path: impl AsRef<Path>, settled: Option<SystemTime>) -> bool {
    let modified = std::fs::metadata(path).and_then(|metadata| metadata.modified());
    match (modified, settled) {
        (Ok(modified), Some(settled)) => modified > settled,
        _ => true,
    }
}

/// The content of `path` as a hash, or `None` when it cannot be read.
fn fingerprint(path: impl AsRef<Path>) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

/// Whether every recorded input file still exists with its exact opened content hash.
pub(crate) fn inputs_unchanged(read: &HashMap<String, (std::path::PathBuf, u64)>) -> bool {
    read.values()
        .all(|(path, hash)| fingerprint(path) == Some(*hash))
}

/// What an open just read, by content: every project file of the graph it
/// loaded, the solution or project it opened, and the configuration around
/// each project. Recorded once the open completes. [DIAG-LSP-REFRESH] (#660)
pub(crate) async fn read_inputs(
    sidecar: &SidecarManager,
    target: &str,
) -> HashMap<String, (std::path::PathBuf, u64)> {
    let documents = match super::engine_documents_holding_workspace(sidecar).await {
        Ok(documents) => documents,
        Err(error) => {
            tracing::warn!(%error, "Opened inputs not fingerprinted; every watched input reloads");
            return HashMap::new();
        }
    };
    let projects = project_directories(&documents);
    let ambient = projects
        .iter()
        .flat_map(|project| paths::project_ambient_inputs(Path::new(project)).collect::<Vec<_>>());
    documents
        .iter()
        .map(|document| std::path::PathBuf::from(&document.project_path))
        .chain([std::path::PathBuf::from(target)])
        .chain(ambient)
        .filter_map(|path| {
            let hash = fingerprint(&path)?;
            Some((paths::comparison_key(&path.to_string_lossy()), (path, hash)))
        })
        .collect()
}
