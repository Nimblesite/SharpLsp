//! Sidecar lifecycle manager — spawn, health monitoring, crash recovery.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::process::Child;
use tokio::sync::Mutex;
use tracing::{error, info, warn};

use crate::host_state::Host;
use crate::signal::Signal;

use super::protocol::Envelope;
use super::transport::{FramedTransport, ProgressOutput};

mod connect;
mod exchange;
pub(crate) use exchange::CompilerRefusal;
mod hand_over;
pub(crate) use hand_over::closed_text;
mod health;
mod launch;
#[cfg(test)]
use launch::{fxhash, installed_sidecar_exe, sidecar_launch_on};
use launch::{ipc_path, sidecar_launch};
mod open_gate;
pub(crate) use open_gate::WorkspaceOpenTicket;
mod preemption;
pub(crate) use preemption::{Asking, ReadAhead};
mod recovery;
mod request;
use request::request_budget;
mod shutdown;
mod slow;
mod warm_up;
pub(crate) use warm_up::SETTLE as WARM_UP_SETTLE;

#[cfg(test)]
mod arrival_order_tests;
#[cfg(test)]
mod busy_edit_tests;
#[cfg(test)]
mod hand_over_model_tests;

#[cfg(test)]
mod preemption_rules_tests;
#[cfg(test)]
mod preemption_tests;

#[cfg(test)]
mod test_compiler;

#[cfg(test)]
mod warm_up_tests;

/// Maximum backoff delay for crash recovery. `[SIDECAR-RECOVERY-BACKOFF]`
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Initial backoff delay.
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
/// Health ping interval. `[SIDECAR-HEALTH-ACTIVITY]`
const PING_INTERVAL: Duration = Duration::from_secs(5);
/// Ping response timeout.
const PING_TIMEOUT: Duration = Duration::from_secs(2);
/// How long to wait for the sidecar READY signal. `[SIDECAR-STARTUP-HANDSHAKE]`
const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// Response budget for ordinary sidecar requests. Anything slower is wedged,
/// not busy — see `[SIDECAR-IPC-TIMEOUT]`.
const REQUEST_TIMEOUT: Duration = Duration::from_mins(2);
/// Response budget for `workspace/open`, which legitimately runs a full
/// `MSBuild` design-time build (minutes on a cold `NuGet` cache).
const WORKSPACE_OPEN_TIMEOUT: Duration = Duration::from_mins(10);
/// Owns one compiler process and its connection. Implements [SIDECAR-ARCHITECTURE-OWNERSHIP].
pub struct SidecarManager {
    /// The root of the host state this compiler serves. [SHARPLSP-ARCHITECTURE-STATE]
    host: Host,
    /// The editor request the workspace is being opened for; zero is none.
    load_id: Signal<u64>,
    /// Display name for logging.
    name: String,
    /// Command to spawn the sidecar.
    spawn_command: String,
    /// Arguments for the spawn command.
    spawn_args: Vec<String>,
    /// Socket path for IPC.
    socket_path: String,
    /// The running child process.
    child: Mutex<Option<Child>>,
    /// The IPC transport.
    transport: Mutex<Option<FramedTransport>>,
    /// The workspace this sidecar last opened. Every `workspace/open` holds it,
    /// so a watched-file reload and a solution switch cannot interleave their
    /// opens and a reload reopens the last one ([DIAG-LSP-REFRESH], #494).
    workspace: Mutex<crate::workspace_open::OpenedWorkspace>,
    /// Monotonic non-zero request ID (`[SIDECAR-IPC-CORRELATION]`).
    next_id: AtomicU32,
    /// Last successful connection or frame exchange (`[SIDECAR-HEALTH-ACTIVITY]`).
    activity: health::ActivityTracker,
    /// Current backoff duration for crash recovery.
    backoff: Mutex<Duration>,
    /// Earliest instant a respawn may be attempted after a spawn-time failure.
    /// Spawn failures (e.g. a sidecar that exits before READY) must engage the
    /// same throttle as crashes so a persistent failure cannot trigger an
    /// unthrottled respawn storm — one doomed process per LSP request. (#152)
    spawn_retry_after: Mutex<Option<Instant>>,
    /// Set before shutdown begins so background callers stop retrying or respawning.
    shutting_down: AtomicBool,
    /// Set once the health monitor runs, so each manager runs one.
    monitored: AtomicBool,
    /// Set once the first `workspace/open` has answered, whatever it answered.
    workspace_open_finished: AtomicBool,
    /// Selection generations of scheduled opens whose `workspace/open` has not completed.
    pending_workspace_opens: open_gate::PendingOpens,
    /// Wakes semantic requests waiting for scheduled workspace opens to complete.
    workspace_open_notify: tokio::sync::Notify,
    /// Whether any `workspace/open` was asked of this sidecar, even one still
    /// queued: until then its first document opens its own workspace.
    /// [SCRIPT-ROUTE-LAZY]
    workspace_open_requested: AtomicBool,
    /// A new process must receive its previous compiler inputs before serving requests.
    ever_connected: AtomicBool,
    /// Bumped by every successful connect, so crash handling for one
    /// connection never tears down the replacement that followed it.
    connections: AtomicU64,
    /// Compiler-specific session metadata, with weak access to canonical VFS inputs.
    session: recovery::SessionInputs,
    /// Code lenses an interactive request may preempt ([SHARPLSP-FEATURES-CODE-LENS], #504).
    preemption: preemption::Preemption,
    /// The background warm-up of each opened workspace ([SHARPLSP-FEATURES-WARM-UP], #513).
    warm_up: warm_up::WarmUp,
    /// Source ownership for replaying open documents to the correct compiler.
    language: Option<crate::tree_sitter_parse::LangId>,
    /// Out-of-band event lines the sidecar writes to its stdout after the
    /// READY handshake (`SHARPLSP-EVENT <name> <payload>`). Forwarded by a
    /// per-child reader task so the pipe never fills; survives respawns
    /// because every new child is wired to the same sender.
    /// [SCRIPT-FILEBASED-REFERENCES-FALLBACK]
    events_tx: tokio::sync::mpsc::UnboundedSender<String>,
    /// The receiving half of `events_tx`, handed out once via
    /// [`SidecarManager::take_event_receiver`].
    events_rx: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<String>>>,
    /// Typed IPC notifications, independent of request/response traffic.
    notifications_tx: tokio::sync::mpsc::UnboundedSender<CompilerEvent>,
    /// Single consumer for compiler-workspace invalidations.
    notifications_rx: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<CompilerEvent>>>,
}

/// Messages handled by the compiler's one event pump, in queue order.
pub(crate) enum CompilerEvent {
    /// An ordinary IPC notification.
    Sidecar(Envelope),
    /// An already-decoded project step or the host's terminal progress event.
    LoadProgress(lsp_server::Notification),
    /// The walk an edit started has warmed every project again: lens counts
    /// answered meanwhile may be stale. [SHARPLSP-FEATURES-WARM-UP]
    Warm,
}

/// Each single-consumer queue hands its receiver out once.
fn take_receiver<T>(receiver: &std::sync::Mutex<Option<T>>) -> Option<T> {
    receiver.lock().ok().and_then(|mut slot| slot.take())
}

impl SidecarManager {
    /// Create a new sidecar manager.
    pub fn new(
        host: &Host,
        name: &str,
        spawn_command: &str,
        spawn_args: Vec<String>,
        socket_path: &str,
    ) -> Self {
        let (events_tx, events_rx) = tokio::sync::mpsc::unbounded_channel();
        let (notifications_tx, notifications_rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            host: host.clone(),
            load_id: Signal::default(),
            name: name.to_string(),
            spawn_command: spawn_command.to_string(),
            spawn_args,
            socket_path: socket_path.to_string(),
            child: Mutex::new(None),
            transport: Mutex::new(None),
            workspace: Mutex::default(),
            next_id: AtomicU32::new(1),
            activity: health::ActivityTracker::default(),
            backoff: Mutex::new(INITIAL_BACKOFF),
            spawn_retry_after: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            monitored: AtomicBool::new(false),
            workspace_open_finished: AtomicBool::new(false),
            pending_workspace_opens: open_gate::PendingOpens::default(),
            workspace_open_notify: tokio::sync::Notify::new(),
            workspace_open_requested: AtomicBool::new(false),
            ever_connected: AtomicBool::new(false),
            connections: AtomicU64::new(0),
            session: recovery::SessionInputs::default(),
            preemption: preemption::Preemption::default(),
            warm_up: warm_up::WarmUp::default(),
            language: None,
            events_tx,
            events_rx: std::sync::Mutex::new(Some(events_rx)),
            notifications_tx,
            notifications_rx: std::sync::Mutex::new(Some(notifications_rx)),
        }
    }

    /// The root of the host state this compiler serves.
    pub(crate) const fn host(&self) -> &Host {
        &self.host
    }

    /// Correlate the progress of the open about to run with the editor request
    /// `load_id`; zero for an automatic reload. The caller holds the workspace.
    pub(crate) fn load_for(&self, load_id: u64) {
        let _previous = self.load_id.set(load_id);
    }

    /// The editor request the workspace is being opened for.
    pub(crate) fn load_id(&self) -> u64 {
        self.load_id.get()
    }

    /// Returns the display name of this sidecar.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Hand out the single receiver for this sidecar's out-of-band stdout
    /// events (`SHARPLSP-EVENT` lines). Returns `None` after the first call.
    pub fn take_event_receiver(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<String>> {
        take_receiver(&self.events_rx)
    }

    /// Receive sidecar-originated notifications even with no request in flight.
    pub fn take_notification_receiver(
        &self,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<CompilerEvent>> {
        take_receiver(&self.notifications_rx)
    }

    /// Order the end of an open after its IPC progress. This queue never blocks the compiler.
    pub(crate) fn queue_load_progress(&self, event: lsp_server::Notification) -> Result<()> {
        self.notifications_tx
            .send(CompilerEvent::LoadProgress(event))?;
        Ok(())
    }

    /// The IPC decoder and the terminal callback send through the same FIFO.
    pub(crate) fn progress_output(&self) -> ProgressOutput {
        (
            crate::load_progress::language_name(self),
            self.notifications_tx.clone(),
        )
    }

    /// Whether the first `workspace/open` has answered, so a sidecar that is still
    /// not loaded is not on its way to being loaded.
    pub fn workspace_open_finished(&self) -> bool {
        self.workspace_open_finished.load(Ordering::Acquire)
    }

    /// A request of `method` has arrived for this compiler: the background
    /// work it preempts yields now, before the request's first exchange, which
    /// need not be `method` itself. [SHARPLSP-FEATURES-CODE-LENS]
    pub fn yield_to(&self, method: &str) {
        self.preemption.preempt_for(method);
    }

    /// Record that a `workspace/open` is on its way to this sidecar. Returns
    /// whether one already was.
    pub fn request_workspace_open(&self) -> bool {
        self.workspace_open_requested.swap(true, Ordering::AcqRel)
    }

    /// Whether a `workspace/open` was ever asked of this sidecar.
    pub fn workspace_open_requested(&self) -> bool {
        self.workspace_open_requested.load(Ordering::Acquire)
    }

    /// Synchronously reserve a pending `workspace/open` slot before spawning read-ahead.
    /// Dropping or releasing the returned ticket wakes waiting semantic callers.
    pub(crate) fn begin_workspace_open(
        self: &Arc<Self>,
        generation: Option<u64>,
    ) -> WorkspaceOpenTicket {
        let _ = self.request_workspace_open();
        self.announce_open(generation);
        WorkspaceOpenTicket {
            sidecar: Some(Arc::clone(self)),
            generation,
        }
    }

    /// Record that the first `workspace/open` has answered.
    pub fn mark_workspace_open_finished(&self) {
        self.workspace_open_finished.store(true, Ordering::Release);
    }

    /// Whether a workspace was opened in this sidecar, or an open is in flight
    /// (it holds the workspace lock). A sidecar nothing opened has no documents,
    /// and asking it for some would start its process ([SCRIPT-ROUTE-LAZY], #554).
    pub fn has_workspace(&self) -> bool {
        self.workspace
            .try_lock()
            .map_or(true, |opened| opened.target.is_some())
    }

    /// The language this compiler serves; `None` for a test double.
    pub fn language(&self) -> Option<crate::tree_sitter_parse::LangId> {
        self.language
    }

    /// Whether graceful shutdown has begun for this manager.
    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    /// The workspace this sidecar last opened, held across a whole
    /// `workspace/open` so a reload and a switch can never interleave
    /// ([DIAG-LSP-REFRESH], #494).
    pub(crate) async fn lock_workspace(
        &self,
    ) -> tokio::sync::MutexGuard<'_, crate::workspace_open::OpenedWorkspace> {
        self.workspace.lock().await
    }

    /// Create a manager for the C# sidecar.
    pub fn csharp(host: &Host, workspace_root: &Path) -> Self {
        Self::for_language(
            host,
            crate::tree_sitter_parse::LangId::CSharp,
            "C# (Roslyn)",
            "csharp",
            "SharpLsp.Sidecar.CSharp",
            workspace_root,
        )
    }

    /// Create a manager for the F# sidecar.
    pub fn fsharp(host: &Host, workspace_root: &Path) -> Self {
        Self::for_language(
            host,
            crate::tree_sitter_parse::LangId::FSharp,
            "F# (FCS)",
            "fsharp",
            "SharpLsp.Sidecar.FSharp",
            workspace_root,
        )
    }

    /// A manager for one language's sidecar: `sharplsp-sidecar-<kind>` on `PATH`,
    /// the `sidecar-<kind>` installed layout, or the `project` run from source.
    fn for_language(
        host: &Host,
        language: crate::tree_sitter_parse::LangId,
        name: &str,
        kind: &str,
        project: &str,
        workspace_root: &Path,
    ) -> Self {
        let socket_path = ipc_path(host, &format!("sharplsp-{kind}"), workspace_root);
        let (command, args) = sidecar_launch(
            &format!("sharplsp-sidecar-{kind}"),
            &format!("sidecar-{kind}"),
            project,
            &socket_path,
        );
        Self {
            language: Some(language),
            ..Self::new(host, name, &command, args, &socket_path)
        }
    }

    /// Send a single ping over the live transport (test seam exercising
    /// [`Self::ping_locked`] without waiting for [`PING_INTERVAL`]).
    #[cfg(test)]
    pub async fn health_check(&self) -> Result<()> {
        let mut guard = self.transport.lock().await;
        self.ping_locked(&mut guard).await
    }

    /// The connection a health check is about to judge.
    pub fn connection(&self) -> u64 {
        self.connections.load(Ordering::Acquire)
    }

    /// Handle a failed health check of `failed` ([`Self::connection`]): tear
    /// that connection down and back off before the next spawn. A queued
    /// request may already have connected a replacement since — a timed-out
    /// ping drops its own connection — and that replacement is left serving.
    /// `[SIDECAR-RECOVERY-BACKOFF]`
    pub async fn handle_crash(&self, failed: u64) {
        let mut transport = self.transport.lock().await;
        if self.connection() != failed {
            info!(sidecar = %self.name, "Sidecar already replaced after the failed health check");
            return;
        }
        error!(sidecar = %self.name, "Sidecar crashed, cleaning up");
        self.disconnect(&mut transport).await;
        drop(transport);
        let delay = self.grow_backoff().await;

        warn!(
            sidecar = %self.name,
            delay_secs = delay.as_secs(),
            "Will restart after backoff"
        );
        tokio::time::sleep(delay).await;
    }

    /// Run the health monitoring loop — pings the sidecar periodically.
    /// On failure, triggers crash recovery with exponential backoff.
    /// Must be called from within a tokio runtime (e.g. via `runtime.spawn`).
    /// Runs at most once per manager: a later call returns at once, so every
    /// successful `workspace/open`, including a reopen after a failed first
    /// open, can ask for it.
    pub async fn start_health_monitor(self: Arc<Self>) {
        if self.monitored.swap(true, Ordering::AcqRel) {
            return;
        }
        health::health_loop(self).await;
    }
}

#[cfg(test)]
impl SidecarManager {
    /// Test-only: a manager pre-wired to an in-memory stream, so pipeline
    /// tests (e.g. the diagnostics push pipeline) can script sidecar
    /// responses without spawning a real process.
    pub(crate) async fn connected_to_stream_for_tests(
        host: &Host,
        stream: tokio::io::DuplexStream,
    ) -> Self {
        let manager = Self::new(host, "test", "unused-command", vec![], "unused-endpoint");
        *manager.transport.lock().await = Some(FramedTransport::from_stream(stream));
        manager
    }

    /// Test-only: [`Self::connected_to_stream_for_tests`] as one language's
    /// compiler, so open buffers route to it the way they route to a real one.
    pub(crate) async fn compiler_on_stream_for_tests(
        host: &Host,
        stream: tokio::io::DuplexStream,
        language: crate::tree_sitter_parse::LangId,
    ) -> Self {
        let mut manager = Self::connected_to_stream_for_tests(host, stream).await;
        manager.language = Some(language);
        manager
    }
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "manager_request_tests.rs"]
mod request_tests;

#[cfg(test)]
#[path = "manager_path_tests.rs"]
mod path_tests;
