//! Observe completed build outputs with lspkit's native watcher. [TEST-REACTIVITY-BUILD]
use std::path::PathBuf;
use std::time::Duration;

use crossbeam_channel::Sender;
use lsp_server::{Message, Notification};
use lspkit_server::live::{ChangeEvent, FileWatcher};
use serde::Deserialize;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};
use tracing::{debug, warn};

use crate::paths;

/// What a build writes, as far as knowing when it is over goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Output {
    /// An assembly: more files may follow, after a pause on a busy machine.
    Assembly,
    /// `MSBuild`'s own file list, the last file a build writes.
    FileList,
}

impl Output {
    /// How long the outputs stay quiet after this one before the build counts as over: `quiet`
    /// in `src/proofs/BuildSettling.lean`.
    const fn quiet(self) -> Duration {
        match self {
            Self::Assembly => Duration::from_secs(2),
            Self::FileList => Duration::from_millis(500),
        }
    }
}

/// The client's current discovery targets, including solutions outside workspace folders.
#[derive(Deserialize)]
pub struct WatchTargets {
    /// Native solution, project or workspace-folder paths.
    pub targets: Vec<String>,
}

/// Watcher tasks belong to the server session and release their sender clones on shutdown.
#[derive(Default)]
pub struct BuildMonitor(Vec<JoinHandle<()>>);

impl BuildMonitor {
    /// Replace subscriptions when the selected solution or workspace changes.
    pub fn replace(&mut self, targets: &[String], runtime: &Runtime, sender: &Sender<Message>) {
        self.clear();
        for root in paths::build_watch_roots(targets) {
            match FileWatcher::new(&root) {
                Ok(watcher) => self
                    .0
                    .push(runtime.spawn(observe(watcher, root, sender.clone()))),
                Err(error) => warn!(%error, "Build output monitoring could not start"),
            }
        }
    }

    /// Abort before the LSP writer waits for all its senders to close.
    fn clear(&mut self) {
        for task in self.0.drain(..) {
            task.abort();
        }
    }
}

impl Drop for BuildMonitor {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Only compiler outputs invalidate discovery; source edits and discovery reads do not.
fn output(change: &ChangeEvent) -> Option<Output> {
    let (ChangeEvent::Touched(files) | ChangeEvent::Removed(files)) = change else {
        return matches!(change, ChangeEvent::Rescan).then_some(Output::Assembly);
    };
    if files.iter().any(|path| paths::is_build_file_list(path)) {
        return Some(Output::FileList);
    }
    let assembly = files.iter().any(|path| paths::is_built_assembly(path));
    assembly.then_some(Output::Assembly)
}

/// Coalesce output writes without occupying the LSP request loop.
async fn observe(mut watcher: FileWatcher, root: PathBuf, sender: Sender<Message>) {
    let mut deadline = None;
    loop {
        tokio::select! {
            change = watcher.next() => match change {
                Some(change) => {
                    let quiet = output(&change).map(Output::quiet);
                    deadline = quiet.map(|quiet| Instant::now() + quiet).or(deadline);
                }
                None => break,
            },
            () = settled(deadline) => {
                deadline = None;
                if !publish(&root, &sender) { break; }
            }
        }
    }
}

/// An unarmed timer waits for the first output event without polling.
async fn settled(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Publish one settled output revision for every editor, independent of VS Code tasks.
fn publish(root: &std::path::Path, sender: &Sender<Message>) -> bool {
    let params = serde_json::json!({ "root": paths::path_to_uri(&root.to_string_lossy()).ok() });
    debug!("Build outputs settled; invalidating test discovery");
    sender
        .send(Message::Notification(Notification::new(
            "sharplsp/buildCompleted".to_string(),
            params,
        )))
        .is_ok()
}

/// Route native build input subscriptions without occupying request dispatch.
pub(crate) fn handle_build_watch(
    notif: &Notification,
    services: &mut super::HostServices,
    runtime: &Runtime,
    sender: &Sender<Message>,
) -> bool {
    if notif.method != "sharplsp/watchBuilds" {
        return false;
    }
    match serde_json::from_value::<WatchTargets>(notif.params.clone()) {
        Ok(watch) => services.builds.replace(&watch.targets, runtime, sender),
        Err(error) => warn!(%error, "Invalid build monitoring targets"),
    }
    true
}

#[cfg(test)]
#[path = "build_monitor_tests.rs"]
mod tests;
