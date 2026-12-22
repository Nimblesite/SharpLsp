//! Which compilers a watched-file batch concerns: only those whose loaded graph
//! a touched path belongs to, so a project no compiler loaded never reloads one.
//! [DIAG-LSP-REFRESH] [DIAG-ARCHITECTURE-SCOPE] [DIAG-RESTORE]

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::Result;
use lsp_types::{FileChangeType, FileEvent};

use super::opened_inputs::{
    OpenedInputs, existing_written_after, fingerprint, project_directories, written_after,
};
use crate::paths;
use crate::sidecar::manager::SidecarManager;
use crate::vfs::Vfs;

/// The project-file kinds each compiler loads, in sidecar order: C#, then F#.
const KINDS: [&[&str]; 2] = [&["csproj", "sln", "slnx"], &["fsproj", "sln", "slnx"]];

/// Solution file extensions that determine multi-solution folder ambiguity (#713).
const SOLUTION_KINDS: &[&str] = &["sln", "slnx"];

/// How a touched path can concern a compiler.
enum Touched {
    /// A project or solution file.
    Graph(String),
    /// Inherited or imported build and analyzer configuration.
    Config(String),
    /// An SDK restore output, judged by when it was written.
    Output(String),
    /// A source added, removed or edited.
    Source(String),
    /// A removed path that is no input itself: a folder moved or deleted whole. (#637)
    Vanished(String),
}

impl Touched {
    /// What the path is, as the reload log names it.
    fn kind(&self) -> &'static str {
        match self {
            Self::Graph(_) => "graph",
            Self::Config(_) => "config",
            Self::Output(_) => "output",
            Self::Source(_) => "source",
            Self::Vanished(_) => "vanished",
        }
    }

    /// The touched path itself.
    fn path(&self) -> &str {
        match self {
            Self::Graph(path)
            | Self::Config(path)
            | Self::Output(path)
            | Self::Source(path)
            | Self::Vanished(path) => path,
        }
    }
}

/// Which compilers `changes` concern; a rescan concerns those whose inputs changed.
pub(super) async fn concerned(
    rescan: bool,
    changes: &[FileEvent],
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    vfs: &Vfs,
) -> Result<[bool; 2]> {
    if rescan {
        return rescanned(sidecars, vfs).await;
    }
    let touched = classify(changes)?;
    let mut concerned = [false; 2];
    for ((flag, sidecar), kinds) in concerned.iter_mut().zip(sidecars).zip(KINDS) {
        if let Some(sidecar) = sidecar.filter(|_| !touched.is_empty()) {
            let graph = LoadedGraph::of(sidecar, kinds).await?;
            let trigger = touched.iter().find(|path| graph.concerns(path));
            if let Some(trigger) = trigger {
                log_reload(sidecar, trigger.kind(), Path::new(trigger.path()));
            }
            *flag = trigger.is_some();
        }
    }
    Ok(concerned)
}

/// A rescan reports lost native events, not changed inputs: build churn under
/// `target/` raises one constantly. A compiler reloads only when what it loaded
/// changed on disk after its last open, so a reload never re-restores an
/// unchanged workspace. [DIAG-LSP-REFRESH] [SIDECAR-PROCESS-MEMORY] (#566)
async fn rescanned(sidecars: [Option<&Arc<SidecarManager>>; 2], vfs: &Vfs) -> Result<[bool; 2]> {
    let mut concerned = [false; 2];
    for ((flag, sidecar), kinds) in concerned.iter_mut().zip(sidecars).zip(KINDS) {
        if let Some(sidecar) = sidecar
            && let Some((trigger, path)) = LoadedGraph::of(sidecar, kinds)
                .await?
                .changed_since_open(vfs)
        {
            log_reload(sidecar, trigger, &path);
            *flag = true;
        }
    }
    Ok(concerned)
}

/// Name what reloads a compiler: a reload costs a whole workspace load, so a user's
/// own log must tell which input caused it. (#743)
fn log_reload(sidecar: &SidecarManager, trigger: &str, path: &Path) {
    tracing::info!(
        sidecar = %sidecar.name(),
        trigger,
        path = %path.display(),
        "Changed input reloads compiler"
    );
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
    Ok(if paths::diagnostic_restore_output(&path) {
        Some(Touched::Output(path))
    } else if paths::is_project_graph_file(&path) {
        Some(Touched::Graph(path))
    } else if paths::diagnostic_requires_reload(&path) {
        Some(Touched::Config(path))
    } else if paths::is_user_diagnostic_source(&path) {
        Some(Touched::Source(path))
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
    /// What that open ran with.
    read: Arc<OpenedInputs>,
    /// Project and solution files under a folder target at open (#694).
    folder_projects: Option<BTreeMap<String, PathBuf>>,
    /// When its last open completed.
    settled: Option<SystemTime>,
    /// The project-file kinds its language loads.
    kinds: &'static [&'static str],
}

impl LoadedGraph {
    /// Read once any open in progress completes, so it is the graph it loaded.
    async fn of(sidecar: &SidecarManager, kinds: &'static [&'static str]) -> Result<Self> {
        let (target, started, settled, read, folder_projects) = {
            let opened = sidecar.lock_workspace().await;
            (
                opened.target.clone(),
                opened.started,
                opened.settled,
                Arc::clone(&opened.read),
                opened.folder_projects.clone(),
            )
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
            folder_projects,
            settled,
            kinds,
        })
    }

    /// Whether `touched` can change what this compiler compiles. What the last
    /// open already ran with, or without, concerns it no more: an editor reports a
    /// freshly written solution's files after opening it, and a reload for them
    /// retired every offered code action (#660), while each repeat of one change
    /// reloaded again (#743). A loaded source that still exists needs no
    /// reload, since closed-file sync hands over its text. Restore outputs count
    /// from when the open completed, since its own restore wrote them.
    fn concerns(&self, touched: &Touched) -> bool {
        if self.failed_ambiguous_folder() {
            return self.resolves_ambiguous_solutions(touched);
        }
        match touched {
            Touched::Output(path) => {
                self.owns_output(path)
                    && if paths::exists(path) {
                        written_after(path, self.settled)
                    } else {
                        self.lost(path)
                    }
            }
            Touched::Vanished(path) => self.files.iter().any(|file| paths::path_within(path, file)),
            Touched::Graph(path) => self.loads_project_file(path) && self.unread(path),
            Touched::Config(path) => self.configures(path) && self.unread(path),
            Touched::Source(path) => self.contains(path) && self.source_moved(path),
        }
    }

    /// True when the last workspace open failed (`settled` is absent or predates `started`).
    fn open_failed(&self) -> bool {
        self.started
            .is_some_and(|started| self.settled.is_none_or(|settled| settled < started))
    }

    /// True when the last open failed on a folder holding more than one solution (#713).
    fn failed_ambiguous_folder(&self) -> bool {
        self.open_failed()
            && self.folder_projects.as_ref().is_some_and(|projects| {
                projects
                    .values()
                    .filter(|path| paths::has_extension(path, SOLUTION_KINDS))
                    .count()
                    > 1
            })
    }

    /// Only solution creation/removal (or a vanished folder holding one) can resolve
    /// multi-solution ambiguity; `.csproj` edits can only repeat the same failure (#713).
    fn resolves_ambiguous_solutions(&self, touched: &Touched) -> bool {
        match touched {
            Touched::Graph(path) => {
                paths::has_extension(path, SOLUTION_KINDS) && self.loads_project_file(path)
            }
            Touched::Vanished(path) => self.folder_projects.as_ref().is_some_and(|projects| {
                projects.values().any(|file| {
                    paths::has_extension(file, SOLUTION_KINDS)
                        && paths::path_within(path, &file.to_string_lossy())
                })
            }),
            _ => false,
        }
    }

    /// Whether the project or configuration file at `path` differs from what the
    /// open read: other content, a write once the open began, or a file it never
    /// read. Content, not a timestamp, decides: a restored time hides no edit.
    fn unread(&self, path: &str) -> bool {
        match self.read.hash(path) {
            Some(read) => fingerprint(path) != Some(read) || written_after(path, self.started),
            None => paths::exists(path) || self.lost(path),
        }
    }

    /// Whether the open may have run with the missing file at `path`: it read or
    /// loaded it, it failed, or the file could have gone while it ran. Otherwise it
    /// already ran without it, and its removal is consumed. (#743)
    fn lost(&self, path: &str) -> bool {
        self.read.hash(path).is_some()
            || self.knows(path)
            || self.open_failed()
            || paths::directory_of(path)
                .is_some_and(|directory| existing_written_after(directory, self.started))
    }

    /// Whether the source at `path` came or went since the open. An edit in place
    /// changes no project, even of a source every project leaves out. (#743)
    fn source_moved(&self, path: &str) -> bool {
        if paths::exists(path) {
            !self.knows(path) && (self.open_failed() || !self.read.left_out(path))
        } else {
            !self.read.left_out(path) && self.lost(path)
        }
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

    /// First input that changed after the compiler's last open, or `None` when
    /// unchanged. Compares loaded files, their directories, deduped ambient
    /// config (one `stat` each), recorded inputs, and — for folder targets — the
    /// project-file set under the folder so projects created or removed inside an
    /// already-existing subdirectory are never missed (#153, #694, #713).
    fn changed_since_open(&self, vfs: &Vfs) -> Option<(&'static str, PathBuf)> {
        self.changed_loaded_file(vfs)
            .or_else(|| self.changed_ambient())
            .or_else(|| self.changed_recorded())
            .or_else(|| self.changed_opened_target())
    }

    /// Any closed loaded source/project file modified, deleted, or directory gaining an untracked input.
    fn changed_loaded_file(&self, vfs: &Vfs) -> Option<(&'static str, PathBuf)> {
        if let Some(file) = self
            .files
            .iter()
            .find(|file| self.loaded_file_changed(file, vfs))
        {
            return Some(("file", PathBuf::from(file)));
        }
        let dirs: BTreeSet<_> = self.files.iter().filter_map(paths::directory_of).collect();
        dirs.into_iter()
            .find(|dir| written_after(dir, self.settled) && self.has_untracked_input(dir))
            .map(|dir| ("directory", dir))
    }

    /// Open-in-VFS sources already live in the compiler via `didChange`; saving one
    /// on disk needs no workspace reload unless it was deleted (#713).
    fn loaded_file_changed(&self, file: &str, vfs: &Vfs) -> bool {
        if paths::is_diagnostic_source(file)
            && vfs.get_content_for_path_canonical(file).is_some()
            && paths::exists(file)
        {
            return false;
        }
        written_after(file, self.settled)
    }

    /// True when `dir` holds a new diagnostic input not in `self.inputs`, directly or
    /// in a directory created or changed beneath it, or cannot be read (#713).
    fn has_untracked_input(&self, dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return true;
        };
        let known = |file: &Path| {
            let file = file.to_string_lossy();
            self.knows(&file) || self.read.left_out(&file) || self.read.hash(&file).is_some()
        };
        entries.flatten().map(|entry| entry.path()).any(|path| {
            if path.is_dir() {
                written_after(&path, self.settled) && paths::holds_unknown_source(&path, &known)
            } else {
                paths::is_diagnostic_input(&path) && !known(&path)
            }
        })
    }

    /// Deduped inherited configuration / restore assets modified since open (1 `stat` each).
    fn changed_ambient(&self) -> Option<(&'static str, PathBuf)> {
        let ambient: BTreeSet<_> = self
            .projects
            .iter()
            .flat_map(|project| paths::project_ambient_inputs(Path::new(project)))
            .collect();
        ambient
            .into_iter()
            .find(|path| existing_written_after(path, self.settled))
            .map(|path| ("ambient", path))
    }

    /// Any input recorded at open that was deleted or modified since open.
    fn changed_recorded(&self) -> Option<(&'static str, PathBuf)> {
        self.read
            .paths()
            .find(|path| written_after(path, self.settled))
            .map(|path| ("recorded", path.clone()))
    }

    /// Opened file edited, or folder's project-file set added/removed/edited (#694, #713).
    fn changed_opened_target(&self) -> Option<(&'static str, PathBuf)> {
        let target = self.target.as_deref()?;
        let since = self.settled.or(self.started);
        let Some(recorded) = &self.folder_projects else {
            return written_after(target, since).then(|| ("opened", PathBuf::from(target)));
        };
        let Some(current) = paths::folder_project_files(target) else {
            return Some(("folder_missing", PathBuf::from(target)));
        };
        if self.failed_ambiguous_folder() {
            return diff_folder_membership(recorded, &current, SOLUTION_KINDS);
        }
        diff_folder_projects(recorded, &current, self.kinds, since)
    }

    /// A project file of its language it loaded, its target, or one its folder discovers.
    fn loads_project_file(&self, path: &str) -> bool {
        paths::has_extension(path, self.kinds)
            && (self.inputs.contains(&paths::comparison_key(path))
                || self.target.as_deref().is_some_and(|target| {
                    paths::native_paths_equal(target, path)
                        || (paths::is_directory(target) && paths::walk_reaches(target, path))
                }))
    }

    /// Whether one of its project directories satisfies `matches`.
    fn any_project(&self, matches: impl Fn(&str) -> bool) -> bool {
        self.projects.iter().any(|project| matches(project))
    }
}

/// Detect added or removed project/solution files matching `kinds` under a folder (#694, #713).
fn diff_folder_membership(
    recorded: &BTreeMap<String, PathBuf>,
    current: &BTreeMap<String, PathBuf>,
    kinds: &[&str],
) -> Option<(&'static str, PathBuf)> {
    let matches = |(_, path): &(&String, &PathBuf)| paths::has_extension(path, kinds);
    if let Some((_, path)) = current
        .iter()
        .filter(matches)
        .find(|(key, _)| !recorded.contains_key(*key))
    {
        return Some(("project_added", path.clone()));
    }
    recorded
        .iter()
        .filter(matches)
        .find(|(key, _)| !current.contains_key(*key))
        .map(|(_, path)| ("project_removed", path.clone()))
}

/// Compare folder project snapshots for `kinds`: detects added, removed, or edited
/// project/solution files anywhere under the opened folder (#694).
fn diff_folder_projects(
    recorded: &BTreeMap<String, PathBuf>,
    current: &BTreeMap<String, PathBuf>,
    kinds: &[&str],
    settled: Option<SystemTime>,
) -> Option<(&'static str, PathBuf)> {
    diff_folder_membership(recorded, current, kinds).or_else(|| {
        current
            .values()
            .filter(|path| paths::has_extension(path, kinds))
            .find(|path| written_after(path, settled))
            .map(|path| ("project_modified", path.clone()))
    })
}
