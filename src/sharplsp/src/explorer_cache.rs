//! What the Solution Explorer reads from the compilers — the solution model, an
//! F# project's Compile items and each F# file's symbols — kept per input stamp,
//! and read BEFORE `workspace/open` takes the compiler. The explorer's tree then
//! never waits behind a load, and a refresh asks a compiler only for what
//! changed. Holds the selected solution's entries only: choosing another
//! solution drops the rest. Implements [PERF-PROGRESSIVE-LOAD].

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use anyhow::{Context, Result};
use tracing::{debug, info, warn};

use crate::document_symbols::SidecarDocumentSymbol;
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::LangId;
use crate::vfs::Vfs;
use crate::workspace_symbols::SolutionFileModel;

use sharplsp_load_state::pending;

/// The F# compiler's batched symbol request: every file's tree in one exchange.
const DOCUMENT_SYMBOLS: &str = "textDocument/documentSymbols";

/// What a cached answer was computed from: a file's bytes on disk, or the live
/// buffer of an open document. Either changing makes the answer stale.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Stamp {
    /// The file's modification time and length.
    Disk(Option<SystemTime>, u64),
    /// A hash: of an open document's unsaved text, or of a project and its imports.
    Digest(u64),
}

/// The stamp `path` has now, live buffer first; `None` for a file that is gone.
fn stamp(path: &str, vfs: Option<&Vfs>) -> Option<Stamp> {
    if let Some(text) = vfs.and_then(|vfs| vfs.get_content_for_path_canonical(path)) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        return Some(Stamp::Digest(hasher.finish()));
    }
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp::Disk(meta.modified().ok(), meta.len()))
}

/// The `MSBuild` files every project imports implicitly from its folder upward.
const IMPLICIT_IMPORTS: [&str; 3] = [
    "Directory.Build.props",
    "Directory.Build.targets",
    "Directory.Packages.props",
];

/// A project's stamp: the project file and every implicit import above it, so
/// an edited `Directory.Build.props` re-reads the Compile items it may change.
fn project_stamp(project: &str) -> Option<Stamp> {
    let Stamp::Disk(modified, len) = stamp(project, None)? else {
        return None;
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (modified, len).hash(&mut hasher);
    let folders = Path::new(project).ancestors().skip(1);
    for import in folders.flat_map(|folder| IMPLICIT_IMPORTS.map(|name| folder.join(name))) {
        stamp(&import.to_string_lossy(), None).hash(&mut hasher);
    }
    Some(Stamp::Digest(hasher.finish()))
}

/// One cached answer and the stamp of the input it came from.
type Entry<T> = (Stamp, Arc<T>);

/// Every cached answer, for one solution.
#[derive(Default)]
struct Store {
    /// The solution these entries belong to.
    solution: Option<String>,
    /// The solution file's model.
    model: Option<Entry<SolutionFileModel>>,
    /// Each F# project's Compile items, by project path.
    compile_items: HashMap<String, Entry<Vec<String>>>,
    /// Each F# file's symbols, by file path.
    symbols: HashMap<String, Entry<Vec<SidecarDocumentSymbol>>>,
    /// The compilers that already read this solution ahead of their load: the
    /// editor's pick of the solution the host opened at startup reads nothing again.
    read_ahead: std::collections::HashSet<&'static str>,
}

/// The process-wide store; selecting another solution empties it.
static STORE: Mutex<Option<Store>> = Mutex::new(None);

/// Make `solution` the one the store holds, emptying it of any other. Only the
/// open of a solution selects: a folder or a single file opened beside it, and
/// any late answer for a solution no longer selected, leave the store alone.
fn select(solution: &str) {
    if !crate::workspace_targets::is_solution(Path::new(solution)) {
        return;
    }
    let key = crate::paths::comparison_key(solution);
    let mut guard = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let store = guard.get_or_insert_with(Store::default);
    if store.solution.as_deref() != Some(key.as_str()) {
        *store = Store {
            solution: Some(key),
            ..Store::default()
        };
    }
    drop(guard);
}

/// Run `f` on the store when it holds `solution` (or holds nothing yet, which
/// `solution` then claims); `None` for any other solution, which is answered
/// without the cache, so a stale ask never evicts the selected solution.
fn with_store<T>(solution: &str, f: impl FnOnce(&mut Store) -> T) -> Option<T> {
    let mut guard = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let store = guard.get_or_insert_with(Store::default);
    let key = crate::paths::comparison_key(solution);
    let current = match store.solution.as_deref() {
        None => {
            store.solution = Some(key);
            true
        }
        Some(held) => held == key,
    };
    let answer = current.then(|| f(store));
    drop(guard);
    answer
}

/// The fresh entry for `key`, if one is cached.
fn fresh<T>(entries: &HashMap<String, Entry<T>>, path: &str, now: Option<Stamp>) -> Option<Arc<T>> {
    entries
        .get(&crate::paths::comparison_key(path))
        .filter(|(stamp, _)| sharplsp_load_state::fresh::fresh(stamp, now.as_ref()))
        .map(|(_, value)| Arc::clone(value))
}

/// `solution`'s model when the cache holds it fresh, without asking anyone.
pub(crate) fn cached_model(solution: &str) -> Option<Arc<SolutionFileModel>> {
    let now = stamp(solution, None);
    with_store(solution, |store| {
        store
            .model
            .as_ref()
            .filter(|(stamp, _)| sharplsp_load_state::fresh::fresh(stamp, now.as_ref()))
            .map(|(_, model)| Arc::clone(model))
    })
    .flatten()
}

/// `solution`'s model, read by `sidecar` only when the file changed since.
pub(crate) async fn solution_model(
    solution: &str,
    sidecar: &SidecarManager,
) -> Result<Arc<SolutionFileModel>> {
    if let Some(model) = cached_model(solution) {
        return Ok(model);
    }
    let now = stamp(solution, None);
    let payload = rmp_serde::to_vec(solution).context("serialize solution/read request")?;
    let response = sidecar
        .request("solution/read", payload)
        .await
        .context("sidecar solution/read request")?;
    let model: Arc<SolutionFileModel> =
        Arc::new(rmp_serde::from_slice(&response).context("deserialize solution/read response")?);
    if let Some(now) = now
        && with_store(solution, |store| {
            store.model = Some((now, Arc::clone(&model)));
        })
        .is_some()
    {
        READ_AHEAD_CHANGED.notify_waiters();
    }
    Ok(model)
}

/// `project`'s evaluated Compile items, asked of the F# `sidecar` only when the
/// project file changed since; empty for a project that compiles its folder.
pub(crate) async fn compile_items(
    solution: &str,
    project: &str,
    sidecar: &SidecarManager,
) -> Result<Arc<Vec<String>>> {
    let now = project_stamp(project);
    if let Some(items) =
        with_store(solution, |store| fresh(&store.compile_items, project, now)).flatten()
    {
        return Ok(items);
    }
    let items = Arc::new(crate::project_sources::request_compile_items(project, sidecar).await?);
    if let Some(now) = now {
        let _kept = with_store(solution, |store| {
            drop(store.compile_items.insert(
                crate::paths::comparison_key(project),
                (now, Arc::clone(&items)),
            ));
        });
    }
    Ok(items)
}

/// One file's symbols in the batched answer.
#[derive(serde::Deserialize)]
struct FileSymbols {
    /// The file asked about.
    file_path: String,
    /// Its symbol tree.
    symbols: Vec<SidecarDocumentSymbol>,
}

/// Which F# files a symbol request covers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Coverage {
    /// Every F# file of the solution: a cached file not among them left it,
    /// and leaves the cache too.
    Solution,
    /// Some projects' files only: every other project's entries stay.
    Projects,
}

/// Every F# file's symbols: cached ones as they are, the rest asked of the F#
/// `sidecar` in ONE batched request it parses in parallel.
pub(crate) async fn fsharp_symbols(
    solution: &str,
    files: &[String],
    coverage: Coverage,
    sidecar: &SidecarManager,
    vfs: Option<&Vfs>,
) -> Result<HashMap<String, Arc<Vec<SidecarDocumentSymbol>>>> {
    let stamps: Vec<(String, Option<Stamp>)> = files
        .iter()
        .map(|file| (file.clone(), stamp(file, vfs)))
        .collect();
    let (mut found, missing) = with_store(solution, |store| {
        if coverage == Coverage::Solution {
            let wanted: std::collections::HashSet<String> = files
                .iter()
                .map(|file| crate::paths::comparison_key(file))
                .collect();
            store.symbols.retain(|key, _| wanted.contains(key));
        }
        let mut found = HashMap::new();
        let mut missing = Vec::new();
        for (file, now) in &stamps {
            match fresh(&store.symbols, file, *now) {
                Some(symbols) => drop(found.insert(file.clone(), symbols)),
                None => missing.push(file.clone()),
            }
        }
        (found, missing)
    })
    .unwrap_or_else(|| (HashMap::new(), files.to_vec()));
    if missing.is_empty() {
        return Ok(found);
    }
    let payload = rmp_serde::to_vec(&(missing.as_slice(),))?;
    let response = sidecar.request(DOCUMENT_SYMBOLS, payload).await?;
    let answered: Vec<FileSymbols> = rmp_serde::from_slice(&response)?;
    debug!(
        asked = missing.len(),
        cached = found.len(),
        "F# explorer symbols"
    );
    let stamped: HashMap<&str, Option<Stamp>> = stamps
        .iter()
        .map(|(file, now)| (file.as_str(), *now))
        .collect();
    let loading = sidecar.loading_workspace();
    let mut kept = Vec::with_capacity(answered.len());
    for file in answered {
        let symbols = Arc::new(file.symbols);
        let stale_overlay = loading || sidecar.has_deferred_editor_update(&file.file_path);
        if let Some(Some(now)) = stamped.get(file.file_path.as_str())
            && !(stale_overlay && matches!(now, Stamp::Digest(_)))
        {
            kept.push((
                crate::paths::comparison_key(&file.file_path),
                *now,
                Arc::clone(&symbols),
            ));
        }
        drop(found.insert(file.file_path, symbols));
    }
    let _kept = with_store(solution, |store| {
        for (key, now, symbols) in kept {
            drop(store.symbols.insert(key, (now, symbols)));
        }
    });
    Ok(found)
}

/// The longest anything waits on a scheduled read-ahead before going on.
pub(crate) const READ_AHEAD_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Read-aheads scheduled but not finished, by solution comparison key.
static PENDING: Mutex<pending::Pending<String>> = Mutex::new(Vec::new());
/// Wakes Explorer requests when a model becomes available or a read-ahead finishes.
static READ_AHEAD_CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Announce, synchronously where an open is scheduled, that a read-ahead of
/// `target` is coming: a walk that arrives before it starts waits for it
/// instead of racing it into the compiler's queue behind `workspace/open`.
pub(crate) fn announce(target: &str) {
    select(target);
    let key = crate::paths::comparison_key(target);
    let mut held = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    pending::announce(&mut *held, key);
    drop(held);
}

/// How many read-aheads of `key` are still to finish.
fn pending(key: &str) -> usize {
    let held = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    pending::count(&*held, &key.to_owned())
}

/// One read-ahead of `key` finished, whatever its outcome.
struct Settles(String);

impl Drop for Settles {
    fn drop(&mut self) {
        let mut held = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        pending::settle(&mut *held, &self.0);
        drop(held);
        READ_AHEAD_CHANGED.notify_waiters();
    }
}

/// Wait, at most `limit`, until no read-ahead of `solution` is pending.
pub(crate) async fn read_ahead_settled(solution: &str, limit: std::time::Duration) {
    wait_for_read_ahead(solution, limit, || false).await;
}

/// A lazy listing needs only the solution model. Full symbol read-ahead can keep running.
pub(crate) async fn read_ahead_model_ready(solution: &str, limit: std::time::Duration) {
    wait_for_read_ahead(solution, limit, || cached_model(solution).is_some()).await;
}

/// Wait until a read-ahead provides what the caller needs, or none is pending.
async fn wait_for_read_ahead(solution: &str, limit: std::time::Duration, ready: impl Fn() -> bool) {
    let key = crate::paths::comparison_key(solution);
    let wait = async {
        loop {
            let notified = READ_AHEAD_CHANGED.notified();
            tokio::pin!(notified);
            let woken = notified.as_mut().enable();
            if pending(&key) == 0 || ready() {
                return;
            }
            if !woken {
                notified.await;
            }
        }
    };
    if tokio::time::timeout(limit, wait).await.is_err() {
        debug!(solution, "Explorer walk stopped waiting for a read-ahead");
    }
}

/// Read everything the explorer needs from `sidecar` for `target` before the
/// compiler loads it, so the tree is ready while the load runs. Only a solution
/// is read ahead; a failure is logged and leaves the explorer to ask later.
pub(crate) async fn prefetch(sidecar: &SidecarManager, target: &str, vfs: &Vfs) {
    let settles = Settles(crate::paths::comparison_key(target));
    if !crate::workspace_targets::is_solution(Path::new(target)) {
        return;
    }
    let language = crate::load_progress::language_name(sidecar);
    let Some(first) = with_store(target, |store| store.read_ahead.insert(language)) else {
        // Another solution was selected since: nothing to read ahead for this one.
        return;
    };
    if !first {
        // Another open of this solution reads ahead: this open must not jump
        // the compiler's queue between that read-ahead's requests, so it waits.
        drop(settles);
        debug!(sidecar = %sidecar.name(), "Explorer read-ahead under way; waiting");
        read_ahead_settled(target, READ_AHEAD_WAIT).await;
        return;
    }
    let _settles = settles;
    let started = std::time::Instant::now();
    match sidecar
        .read_ahead(prefetch_solution(sidecar, target, vfs))
        .await
    {
        Ok(files) => info!(
            sidecar = %sidecar.name(),
            files,
            ms = started.elapsed().as_millis(),
            "Solution Explorer read ahead of the load"
        ),
        Err(error) => {
            // Not read: the next open of this solution reads ahead again.
            let _retried = with_store(target, |store| store.read_ahead.remove(language));
            warn!(sidecar = %sidecar.name(), %error, "Explorer read-ahead failed");
        }
    }
}

/// The model, then — for the F# compiler — each F# project's files and their
/// symbols. Returns how many files' symbols are cached.
async fn prefetch_solution(sidecar: &SidecarManager, solution: &str, vfs: &Vfs) -> Result<usize> {
    let model = solution_model(solution, sidecar).await?;
    if sidecar.language() != Some(LangId::FSharp) {
        return Ok(0);
    }
    let mut files = Vec::new();
    for project in model.fsharp_projects() {
        files.extend(crate::project_sources::fsharp_sources(solution, project, sidecar).await);
    }
    Ok(
        fsharp_symbols(solution, &files, Coverage::Solution, sidecar, Some(vfs))
            .await?
            .len(),
    )
}

#[cfg(test)]
#[path = "explorer_cache_tests.rs"]
mod tests;
