//! Native source watching is editor independent. [DIAG-LSP-REFRESH]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use crossbeam_channel::Sender;
use lsp_server::{Message, Notification};
use lspkit_server::live::{ChangeEvent, FileWatcher, ScheduleConfig};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::host_state::{Host, WeakHost};
use crate::paths;
use crate::verify_host::lifecycle::{self, PROOF_FILES_CHANGED};

/// Cross-watcher quiet window before a burst of rescans emits one notification (#694).
const RESCAN_QUIET: Duration = Duration::from_millis(150);

/// Single shared rescan coalescer across every watch scope (#694).
struct RescanCoalescer {
    /// Signals that a watcher observed native event loss.
    signal: Arc<Notify>,
    /// Debounces bursts across all watchers into one `sharplspRescan` notification.
    task: tokio::task::JoinHandle<()>,
}

/// Watch task ownership ends when the active workspace or server changes.
#[derive(Default)]
pub struct InputMonitor {
    /// The selected solution stays watched while compiler membership changes.
    base: Vec<PathBuf>,
    /// Canonical path keys own subscriptions, never diagnostic results.
    tasks: HashMap<(String, bool), tokio::task::JoinHandle<()>>,
    /// One cross-watcher rescan coalescer shared by every scope task.
    rescan: Option<RescanCoalescer>,
}

impl InputMonitor {
    /// Monitor the selected solution, including a target outside editor folders.
    pub fn replace(
        &mut self,
        target: &str,
        host: &Host,
        runtime: &tokio::runtime::Handle,
        inbound: &Sender<Message>,
    ) -> Result<()> {
        self.clear();
        self.base = paths::build_watch_roots(&[target.to_owned()]);
        self.follow(Vec::new(), host, runtime, inbound)
    }

    /// Follow actual compiler inputs without replacing unchanged native subscriptions.
    pub fn follow(
        &mut self,
        roots: Vec<PathBuf>,
        host: &Host,
        runtime: &tokio::runtime::Handle,
        inbound: &Sender<Message>,
    ) -> Result<()> {
        let rescan = self.rescan_signal(runtime, inbound);
        let roots = paths::diagnostic_watch_scopes(self.base.iter().cloned().chain(roots));
        for (key, root) in &roots {
            if !self.tasks.contains_key(key) {
                let watcher = scoped_watcher(root, key.1)?;
                let feed = Feed {
                    host: host.weak(),
                    inbound: inbound.clone(),
                    recursive: key.1,
                    rescan: Arc::clone(&rescan),
                };
                let _previous = self.tasks.insert(key.clone(), feed.watch(watcher, runtime));
            }
        }
        self.retain_scopes(&roots);
        Ok(())
    }

    /// Lazily start the single cross-watcher rescan coalescer for this workspace.
    fn rescan_signal(
        &mut self,
        runtime: &tokio::runtime::Handle,
        inbound: &Sender<Message>,
    ) -> Arc<Notify> {
        let coalescer = self.rescan.get_or_insert_with(|| {
            let signal = Arc::new(Notify::new());
            let task = runtime.spawn(coalesce_rescans(
                Arc::clone(&signal),
                inbound.clone(),
                RESCAN_QUIET,
            ));
            RescanCoalescer { signal, task }
        });
        Arc::clone(&coalescer.signal)
    }

    /// A changed depth retires the old subscription as well as removed directories.
    fn retain_scopes(&mut self, roots: &BTreeMap<(String, bool), PathBuf>) {
        self.tasks.retain(|key, task| {
            let keep = roots.contains_key(key);
            if !keep {
                task.abort();
            }
            keep
        });
    }

    /// Cancel native watching before the request queue is joined.
    fn clear(&mut self) {
        for (_, task) in self.tasks.drain() {
            task.abort();
        }
        if let Some(rescan) = self.rescan.take() {
            rescan.task.abort();
        }
    }
}

/// Keep native depth selection in the shared watcher implementation.
fn scoped_watcher(
    root: &Path,
    recursive: bool,
) -> Result<FileWatcher, lspkit_server::live::WatcherError> {
    if recursive {
        FileWatcher::new(root)
    } else {
        FileWatcher::non_recursive(root)
    }
}

impl Drop for InputMonitor {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Where one watch scope's observations go: the same standard watched-file handler clients
/// use. lspkit owns native watching and event coalescing; this adapter supplies scope.
struct Feed {
    /// The root, whose shown proofs rest on more files than the compilers read. The root
    /// owns the watches, so they do not own it.
    host: WeakHost,
    /// The foreground notification queue.
    inbound: Sender<Message>,
    /// The scope includes folders beneath its root.
    recursive: bool,
    /// Tells the coalescer that native events were lost.
    rescan: Arc<Notify>,
}

impl Feed {
    /// Forward what `watcher` sees until the scope is retired.
    fn watch(
        self,
        watcher: FileWatcher,
        runtime: &tokio::runtime::Handle,
    ) -> tokio::task::JoinHandle<()> {
        let _entered = runtime.enter();
        let mut config = ScheduleConfig::default();
        config.quiet = RESCAN_QUIET;
        runtime.spawn(self.forward(watcher.coalesced(config)))
    }

    /// Forward each burst: inputs to the compilers, proofs and what they rest on to the
    /// verification host.
    async fn forward(self, mut watcher: lspkit_server::live::watcher::CoalescedWatcher) {
        while let Some(trigger) = watcher.next().await {
            let mut events = trigger.events.iter();
            if events.any(|event| matches!(event, ChangeEvent::Rescan)) {
                self.rescan.notify_one();
            }
            let touched: Vec<_> = trigger.events.into_iter().flat_map(changed_paths).collect();
            let proofs = proof_changes(&self.host, &touched);
            let inputs = input_changes(touched, self.recursive);
            let sent = [(PROOF_FILES_CHANGED, proofs), (WATCHED_FILES, inputs)]
                .into_iter()
                .filter(|(_, changes)| !changes.is_empty())
                .all(|(method, changes)| notify_changes(&self.inbound, method, &changes, false));
            if !sent {
                return;
            }
        }
    }
}

/// The changes among `touched` that shown proofs rest on.
fn proof_changes(host: &WeakHost, touched: &[(PathBuf, i32)]) -> Vec<Value> {
    let Some(host) = host.host() else {
        return Vec::new();
    };
    let changes = touched
        .iter()
        // The compilers' inputs already reach the verification host with everyone else's.
        .filter(|(path, _)| !paths::is_diagnostic_input(path))
        .flat_map(|(path, typ)| lifecycle::proof_changes(&host, path, *typ));
    announced(changes)
}

/// Coalesce rescan signals across all watchers over one `quiet` window (#694).
async fn coalesce_rescans(signal: Arc<Notify>, inbound: Sender<Message>, quiet: Duration) {
    loop {
        signal.notified().await;
        loop {
            tokio::select! {
                () = signal.notified() => {}
                () = tokio::time::sleep(quiet) => break,
            }
        }
        if !notify_changes(&inbound, WATCHED_FILES, &[], true) {
            return;
        }
    }
}

/// Announce files the host itself just wrote through the notification the native
/// watcher sends, so the compilers that own them reload even when the platform
/// watcher misses the host's own write. Before the dispatch queue exists there
/// is nobody to tell. [DIAG-LSP-REFRESH]
pub fn written(host: &Host, paths: &[&str]) -> anyhow::Result<()> {
    let changes: Vec<Value> = paths
        .iter()
        .filter_map(|path| crate::paths::path_to_uri(path).ok())
        .map(|uri| json!({ "uri": uri, "type": 2 }))
        .collect();
    let inbound = super::state::inbound(host)?;
    if let Some(inbound) = inbound.filter(|_| !changes.is_empty())
        && !notify_changes(&inbound, WATCHED_FILES, &changes, false)
    {
        tracing::warn!(
            count = changes.len(),
            "written files not announced: dispatch queue closed"
        );
    }
    Ok(())
}

/// The standard watched-file notification.
const WATCHED_FILES: &str = "workspace/didChangeWatchedFiles";

/// Route native observations through the existing foreground notification queue.
fn notify_changes(
    inbound: &Sender<Message>,
    method: &str,
    changes: &[Value],
    rescan: bool,
) -> bool {
    let notification = Notification::new(
        method.to_owned(),
        json!({ "changes": changes, "sharplspRescan": rescan }),
    );
    inbound.send(Message::Notification(notification)).is_ok()
}

/// Only source or project/analyzer metadata enters the compiler invalidation queue.
fn input_changes(touched: Vec<(PathBuf, i32)>, recursive: bool) -> Vec<Value> {
    let inputs = touched
        .into_iter()
        .flat_map(|(path, typ)| scoped_inputs(path, typ, recursive));
    announced(inputs)
}

/// `changes` as LSP `FileEvent`s.
fn announced(changes: impl Iterator<Item = (PathBuf, i32)>) -> Vec<Value> {
    changes
        .filter_map(|(path, typ)| {
            let uri = paths::native_path_to_uri(&path).ok()?;
            Some(json!({ "uri": uri, "type": typ }))
        })
        .collect()
}

/// How recently a reported directory must have been created to be walked.
const ARRIVAL: Duration = Duration::from_secs(10);

/// The compiler inputs one native change names. A folder moved or deleted in
/// one rename names none of its sources: it is announced as removed so the
/// compilers that loaded sources beneath it let them go (#637). A folder that
/// arrives is walked for the sources Linux never named inside it.
fn scoped_inputs(path: PathBuf, typ: i32, recursive: bool) -> Vec<(PathBuf, i32)> {
    if paths::diagnostic_input_in_scope(&path, recursive) {
        // A rename away arrives as a change of the old name: an input that is
        // gone is removed, never read.
        let typ = if path.exists() { typ } else { 3 };
        vec![(path, typ)]
    } else if !recursive {
        Vec::new()
    } else if paths::vanished_container(&path) {
        vec![(path, 3)]
    } else {
        paths::arrived_inputs(&path, ARRIVAL)
            .into_iter()
            .map(|input| (PathBuf::from(input), 2))
            .collect()
    }
}

/// Preserve native create/modify/remove kinds before applying compiler input scope.
fn changed_paths(event: ChangeEvent) -> Vec<(PathBuf, i32)> {
    match event {
        ChangeEvent::Touched(paths) => paths.into_iter().map(|path| (path, 2)).collect(),
        ChangeEvent::Removed(paths) => paths.into_iter().map(|path| (path, 3)).collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
mod tests {
    use super::*;

    /// Linux names only a new folder, never the sources written into it before
    /// its watch existed; the sources must still reach the compilers, while
    /// build output beneath it and a non-recursive scope stay silent. Moving
    /// the folder away then announces it as removed. [DIAG-LSP-REFRESH] (#637)
    #[test]
    fn a_folder_named_alone_announces_the_sources_inside_it() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("Moved");
        std::fs::create_dir_all(folder.join("Nested"))?;
        std::fs::create_dir_all(folder.join("obj"))?;
        std::fs::write(folder.join("Gone.cs"), "")?;
        std::fs::write(folder.join("Nested").join("AlsoGone.fs"), "")?;
        std::fs::write(folder.join("notes.txt"), "")?;
        std::fs::write(folder.join("obj").join("Generated.cs"), "")?;

        let mut arrived = scoped_inputs(folder.clone(), 2, true);
        arrived.sort();
        let names: Vec<_> = arrived
            .iter()
            .filter_map(|(path, _)| paths::file_name_of(path))
            .collect();
        assert_eq!(
            names,
            ["Gone.cs", "AlsoGone.fs"],
            "only real sources: {arrived:?}"
        );
        assert!(
            arrived.iter().all(|(_, typ)| *typ == 2),
            "announced as changed"
        );
        assert!(
            scoped_inputs(folder.clone(), 2, false).is_empty(),
            "non-recursive scope"
        );
        assert!(
            scoped_inputs(folder.join("obj"), 2, true).is_empty(),
            "build output"
        );
        // Windows and macOS report an existing folder whenever a child changes:
        // one created before the arrival window is never walked.
        assert!(
            paths::arrived_inputs(&folder, Duration::ZERO).is_empty(),
            "an existing folder is never walked"
        );

        let packages = root.path().join("node_modules").join("left-pad");
        std::fs::create_dir_all(&packages)?;
        std::fs::write(packages.join("Vendored.cs"), "")?;
        assert!(
            scoped_inputs(packages, 2, true).is_empty(),
            "a package folder arriving is never walked"
        );
        let lock = root.path().join(".git").join("index.lock");
        assert!(
            scoped_inputs(lock, 2, true).is_empty(),
            "VCS churn is never announced as a removal"
        );

        let renamed = folder.join("Gone.cs");
        assert_eq!(
            scoped_inputs(renamed.clone(), 2, true),
            [(renamed.clone(), 2)],
            "a source still on disk changed"
        );

        let outside = tempfile::tempdir()?;
        std::fs::rename(&folder, outside.path().join("Moved"))?;
        assert_eq!(
            scoped_inputs(renamed.clone(), 2, true),
            [(renamed, 3)],
            "a source renamed away is removed, never read"
        );
        assert_eq!(
            scoped_inputs(folder.clone(), 2, true),
            [(folder, 3)],
            "a vanished folder is removed"
        );
        Ok(())
    }

    /// Simultaneous rescan signals from multiple watch scopes collapse into one
    /// `sharplspRescan` notification after the quiet window; a second burst after
    /// the quiet window emits a second notification, and closing `inbound` ends
    /// the coalescer task cleanly. (#694)
    #[test]
    fn rescan_burst_across_watchers_coalesces_into_one_notification() -> anyhow::Result<()> {
        let runtime = tokio::runtime::Runtime::new()?;
        let signal = Arc::new(Notify::new());
        let (tx, rx) = crossbeam_channel::unbounded();
        let quiet = Duration::from_millis(60);
        let task = runtime.spawn(coalesce_rescans(Arc::clone(&signal), tx, quiet));

        for _ in 0..5 {
            signal.notify_one();
            std::thread::sleep(Duration::from_millis(10));
        }
        let Message::Notification(first) = rx.recv_timeout(Duration::from_secs(2))? else {
            anyhow::bail!("expected rescan notification");
        };
        assert_eq!(first.method, "workspace/didChangeWatchedFiles");
        assert_eq!(
            first.params,
            json!({ "changes": [], "sharplspRescan": true })
        );
        assert!(
            rx.recv_timeout(Duration::from_millis(120)).is_err(),
            "five rapid watcher rescans must emit exactly one notification"
        );

        signal.notify_one();
        let Message::Notification(second) = rx.recv_timeout(Duration::from_secs(2))? else {
            anyhow::bail!("expected second rescan notification");
        };
        assert_eq!(second.params["sharplspRescan"], json!(true));

        drop(rx);
        signal.notify_one();
        runtime.block_on(task)?;
        Ok(())
    }
}
