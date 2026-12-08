//! Sidecar lifecycle manager — spawn, health monitoring, crash recovery.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tracing::{Instrument as _, debug, error, info, warn};

use super::protocol::Envelope;
use super::transport::{FramedTransport, ProgressOutput};

mod exchange;
pub(crate) use exchange::CompilerRefusal;
mod launch;
use launch::{LOG_LEVEL_VAR, connect_transport, ipc_path, sidecar_launch, sidecar_log_level};
#[cfg(test)]
use launch::{fxhash, installed_sidecar_exe, sidecar_launch_on};
mod open_gate;
pub(crate) use open_gate::WorkspaceOpenTicket;
mod preemption;
mod recovery;
mod shutdown;
mod warm_up;

#[cfg(test)]
mod arrival_order_tests;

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
/// Legacy facade pending `[SIDECAR-ARCHITECTURE-OWNERSHIP]`.
pub struct SidecarManager {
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
    /// Monotonic request ID.
    // TODO [SIDECAR-IPC-CORRELATION]: validate every response ID before accepting it.
    next_id: AtomicU32,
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
}

/// Each single-consumer queue hands its receiver out once.
fn take_receiver<T>(receiver: &std::sync::Mutex<Option<T>>) -> Option<T> {
    receiver.lock().ok().and_then(|mut slot| slot.take())
}

impl SidecarManager {
    /// Create a new sidecar manager.
    pub fn new(
        name: &str,
        spawn_command: &str,
        spawn_args: Vec<String>,
        socket_path: &str,
    ) -> Self {
        let (events_tx, events_rx) = tokio::sync::mpsc::unbounded_channel();
        let (notifications_tx, notifications_rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            name: name.to_string(),
            spawn_command: spawn_command.to_string(),
            spawn_args,
            socket_path: socket_path.to_string(),
            child: Mutex::new(None),
            transport: Mutex::new(None),
            workspace: Mutex::default(),
            next_id: AtomicU32::new(1),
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
    pub fn csharp(workspace_root: &Path) -> Self {
        Self::for_language(
            crate::tree_sitter_parse::LangId::CSharp,
            "C# (Roslyn)",
            "csharp",
            "SharpLsp.Sidecar.CSharp",
            workspace_root,
        )
    }

    /// Create a manager for the F# sidecar.
    pub fn fsharp(workspace_root: &Path) -> Self {
        Self::for_language(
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
        language: crate::tree_sitter_parse::LangId,
        name: &str,
        kind: &str,
        project: &str,
        workspace_root: &Path,
    ) -> Self {
        let socket_path = ipc_path(&format!("sharplsp-{kind}"), workspace_root);
        let (command, args) = sidecar_launch(
            &format!("sharplsp-sidecar-{kind}"),
            &format!("sidecar-{kind}"),
            project,
            &socket_path,
        );
        Self {
            language: Some(language),
            ..Self::new(name, &command, args, &socket_path)
        }
    }

    /// Spawn and connect unless `connection` already holds a transport. The
    /// caller holds the transport lock during the entire spawn, so no
    /// concurrent caller can spawn a duplicate process.
    async fn connect_if_needed(&self, connection: &mut Option<FramedTransport>) -> Result<()> {
        if connection.is_some() {
            return Ok(());
        }

        self.enforce_spawn_backoff().await?;

        match self.spawn_process().await {
            Ok((child, mut transport)) => {
                if let Some(mut notifications) = transport.take_notifications() {
                    let sender = self.notifications_tx.clone();
                    drop(tokio::spawn(async move {
                        while let Some(notification) = notifications.recv().await {
                            if notification.method.as_deref()
                                == Some(crate::load_progress::SIDECAR_METHOD)
                            {
                                continue; // The IPC decoder already queued this step.
                            }
                            if sender.send(CompilerEvent::Sidecar(notification)).is_err() {
                                return;
                            }
                        }
                    }));
                }
                *self.child.lock().await = Some(child);
                *connection = Some(transport);
                let _previous = self.connections.fetch_add(1, Ordering::AcqRel);
                *self.backoff.lock().await = INITIAL_BACKOFF;
                *self.spawn_retry_after.lock().await = None;
                info!(sidecar = %self.name, "Sidecar connected");
                // A new compiler generation: an answer its predecessor gave, or
                // one given while it was down, is not this one's. [REFERENCES-SALSA]
                crate::semantic_memo::memo().invalidate();
                Ok(())
            }
            Err(err) => {
                self.record_spawn_failure().await;
                Err(err)
            }
        }
    }

    /// Refuse a respawn while a prior spawn failure's backoff window is open.
    /// Without this, `request` would relaunch a doomed sidecar with zero delay
    /// on every semantic LSP request (#152).
    async fn enforce_spawn_backoff(&self) -> Result<()> {
        let retry_after = *self.spawn_retry_after.lock().await;
        if let Some(until) = retry_after {
            let now = Instant::now();
            if now < until {
                let remaining = (until - now).as_millis();
                bail!("sidecar spawn in backoff; {remaining}ms until retry");
            }
        }
        Ok(())
    }

    /// Double the shared backoff, capped at `MAX_BACKOFF`, and return the delay
    /// it held before: the one this failure must wait out.
    async fn grow_backoff(&self) -> Duration {
        let mut backoff = self.backoff.lock().await;
        let delay = *backoff;
        *backoff = (*backoff * 2).min(MAX_BACKOFF);
        delay
    }

    /// Record a spawn-time failure: grow the shared backoff (as crashes do) and
    /// arm the retry gate so the next respawn waits out the delay (#152).
    async fn record_spawn_failure(&self) {
        let delay = self.grow_backoff().await;
        *self.spawn_retry_after.lock().await = Some(Instant::now() + delay);
        warn!(
            sidecar = %self.name,
            delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            "Sidecar spawn failed; backing off before respawn"
        );
    }

    /// Send a request to the sidecar and wait for the response.
    ///
    /// Bounded by a per-method budget: without one, a wedged sidecar handler
    /// blocks the LSP main loop forever — the health monitor deliberately
    /// skips pinging while a request holds the transport, so recovery would
    /// never fire. See `[SIDECAR-IPC-TIMEOUT]`.
    pub async fn request(&self, method: &str, payload: Vec<u8>) -> Result<Vec<u8>> {
        self.request_with_budget(method, payload, request_budget(method))
            .await
    }

    /// Send a request to the sidecar without waiting on `pending_workspace_opens`
    /// (for requests made while already holding `lock_workspace()`).
    pub(crate) async fn request_holding_workspace(
        &self,
        method: &str,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>> {
        self.request_budgeted(method, payload, request_budget(method), None, false)
            .await
    }

    /// [`SidecarManager::request`] with an explicit response budget — health
    /// pings use a much shorter one than semantic requests.
    async fn request_with_budget(
        &self,
        method: &str,
        payload: Vec<u8>,
        budget: Duration,
    ) -> Result<Vec<u8>> {
        self.request_budgeted(method, payload, budget, None, true)
            .await
    }

    /// Propagate the real diagnostic request lifetime through serialized compiler IPC.
    pub async fn request_cancellable(
        &self,
        method: &str,
        payload: Vec<u8>,
        cancel: Option<&lspkit_server::CancellationToken>,
    ) -> Result<Vec<u8>> {
        self.request_budgeted(method, payload, request_budget(method), cancel, true)
            .await
    }

    /// Acquire the serialized compiler session with a cancellable wait and bounded exchange.
    /// One FIFO acquisition covers connecting, numbering and exchange, preventing overtaking.
    /// Implements [SIDECAR-IPC-DRIVER].
    async fn request_budgeted(
        &self,
        method: &str,
        payload: Vec<u8>,
        budget: Duration,
        cancel: Option<&lspkit_server::CancellationToken>,
        wait_open: bool,
    ) -> Result<Vec<u8>> {
        if self.is_shutting_down() {
            bail!("{} sidecar is shutting down", self.name);
        }
        // An interactive request cancels the background work ahead of it before
        // it waits its turn — read-ahead included, so it never waits behind a
        // held read-ahead for the load. [SHARPLSP-FEATURES-CODE-LENS] [PERF-PROGRESSIVE-LOAD]
        self.preemption.preempt_for(method);
        if wait_open {
            self.wait_for_pending_open(method, cancel).await?;
        }
        let background = self.preemption.begin(method, cancel);
        let read_ahead = preemption::read_ahead_token();
        let cancel = background
            .as_ref()
            .map(|work| &work.token)
            .or(cancel)
            .or(read_ahead.as_ref());
        let mut transport_guard =
            lspkit::sidecar::cancellation::until_cancelled(self.transport.lock(), cancel).await?;
        self.session.remember(method, &payload)?;
        let fresh = transport_guard.is_none();
        self.connect_if_needed(&mut transport_guard).await?;
        let exported = crate::telemetry::sidecar_span(&self.name, method);
        let response = self
            .request_connected(&mut transport_guard, method, payload, budget, fresh, cancel)
            .instrument(exported)
            .await;
        drop(transport_guard);
        response
    }

    /// Tear down the connection after a request timeout. The late response
    /// would otherwise be handed to the next caller and desync the framed
    /// protocol, so the transport is dropped and the process killed — the
    /// next request respawns a clean sidecar. `[SIDECAR-IPC-TIMEOUT]`
    async fn fail_timed_out_request<T>(
        &self,
        transport: &mut Option<FramedTransport>,
        method: &str,
        id: u32,
        budget: Duration,
    ) -> Result<T> {
        self.disconnect(transport).await;
        let seconds = budget.as_secs();
        error!(
            sidecar = %self.name,
            method = %method,
            id = id,
            timeout_secs = seconds,
            "Sidecar request timed out; dropping connection for respawn"
        );
        let name = &self.name;
        bail!("{name} sidecar request {method} timed out after {seconds}s")
    }

    /// Spawn the sidecar process and connect via Unix socket.
    /// Returns the child process and transport for the caller to store.
    /// TODO `[SIDECAR-STARTUP-SPAWN]`: pass `--endpoint`, generation, and protocol (the parent PID is passed).
    async fn spawn_process(&self) -> Result<(Child, FramedTransport)> {
        info!(sidecar = %self.name, "Spawning sidecar");

        // TODO [SIDECAR-STARTUP-ENDPOINT]: never unlink a pre-existing unowned socket.
        #[cfg(unix)]
        drop(tokio::fs::remove_file(&self.socket_path).await);

        info!(
            sidecar = %self.name,
            command = %self.spawn_command,
            args = ?self.spawn_args,
            socket = %self.socket_path,
            "Spawning sidecar process"
        );
        let mut command = Command::new(&self.spawn_command);
        let _ = command
            .args(&self.spawn_args)
            .env(LOG_LEVEL_VAR, sidecar_log_level())
            .kill_on_drop(true)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit());
        #[cfg(unix)]
        let _ = command.process_group(0);
        crate::utils::hide_console_window_tokio(&mut command);
        let mut child = command.spawn().with_context(|| {
            format!(
                "failed to spawn {} sidecar: command={:?} args={:?}",
                self.name, self.spawn_command, self.spawn_args
            )
        })?;
        info!(sidecar = %self.name, pid = child.id().unwrap_or(0), "Sidecar process spawned");

        match self.connect_launched_child(&mut child).await {
            Ok(transport) => Ok((child, transport)),
            Err(error) => {
                if let Err(cleanup) = shutdown::terminate_child(&mut child).await {
                    warn!(sidecar = %self.name, %cleanup, "Could not reap a failed sidecar launch");
                }
                Err(error)
            }
        }
    }

    /// Connect after the child published its endpoint, or let the caller terminate it.
    async fn connect_launched_child(&self, child: &mut Child) -> Result<FramedTransport> {
        let socket_path = self.wait_for_ready(child).await?;
        connect_transport(&socket_path, self.progress_output()).await
    }

    /// TODO `[SIDECAR-STARTUP-HANDSHAKE]`: parse and validate versioned READY JSON.
    async fn wait_for_ready(&self, child: &mut Child) -> Result<String> {
        let stdout = child.stdout.take().context("no stdout")?;
        let mut reader = tokio::io::BufReader::new(stdout);
        let mut line = String::new();

        tokio::time::timeout(READY_TIMEOUT, async {
            loop {
                line.clear();
                let bytes = reader.read_line(&mut line).await.context("read stdout")?;
                if bytes == 0 {
                    // #150: a bare "exited before READY" is undiagnosable (it is
                    // exactly what made #110 take multiple log uploads). Reap the
                    // child for its exit status and point at the sidecar log dir,
                    // whose FATAL line the host inherits via the child's stderr.
                    let status = match child.wait().await {
                        Ok(status) => status.to_string(),
                        Err(err) => format!("unknown exit status: {err}"),
                    };
                    let log_dir = std::env::temp_dir().join("sharplsp-logs");
                    bail!(
                        "sidecar exited before READY ({status}); sidecar logs: {}",
                        log_dir.display()
                    );
                }
                if let Some(path) = line.trim().strip_prefix("READY:") {
                    info!(
                        sidecar = %self.name,
                        socket = %path,
                        "Sidecar ready"
                    );
                    // Keep consuming stdout for the life of this child: it now
                    // carries out-of-band `SHARPLSP-EVENT` lines, and an unread
                    // pipe would eventually fill and block the sidecar.
                    drop(tokio::spawn(forward_stdout_events(
                        reader,
                        self.events_tx.clone(),
                        self.name.clone(),
                    )));
                    return Ok(path.to_string());
                }
            }
        })
        .await
        .context("timeout waiting for sidecar READY")?
    }

    /// Send a ping and verify the response.
    ///
    /// Routed through [`SidecarManager::request_with_budget`] so a timed-out
    /// ping poisons the transport instead of abandoning a pending response
    /// mid-stream — an outer timeout that merely drops the read future leaves
    /// a stale frame for the next caller. `[SIDECAR-IPC-TIMEOUT]`
    pub async fn health_check(&self) -> Result<()> {
        let ping_payload = rmp_serde::to_vec("ping")?;
        match self
            .request_with_budget("ping", ping_payload, PING_TIMEOUT)
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => {
                warn!(sidecar = %self.name, "Health check failed: {err:#}");
                Err(err)
            }
        }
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
        health_loop(self).await;
    }
}

#[cfg(test)]
impl SidecarManager {
    /// Test-only: a manager pre-wired to an in-memory stream, so pipeline
    /// tests (e.g. the diagnostics push pipeline) can script sidecar
    /// responses without spawning a real process.
    pub(crate) async fn connected_to_stream_for_tests(stream: tokio::io::DuplexStream) -> Self {
        let manager = Self::new("test", "unused-command", vec![], "unused-endpoint");
        *manager.transport.lock().await = Some(FramedTransport::from_stream(stream));
        manager
    }

    /// Test-only: [`Self::connected_to_stream_for_tests`] as one language's
    /// compiler, so open buffers route to it the way they route to a real one.
    pub(crate) async fn compiler_on_stream_for_tests(
        stream: tokio::io::DuplexStream,
        language: crate::tree_sitter_parse::LangId,
    ) -> Self {
        let mut manager = Self::connected_to_stream_for_tests(stream).await;
        manager.language = Some(language);
        manager
    }
}

/// Forward post-READY `SHARPLSP-EVENT` stdout lines from a sidecar child into
/// the manager's event channel, so out-of-band notifications (e.g. a settled
/// file-based restore) reach the host without a socket round-trip — and so
/// the pipe can never fill and block the sidecar. Ends at child exit (EOF);
/// each respawned child gets its own forwarder wired to the same channel.
/// [SCRIPT-FILEBASED-REFERENCES-FALLBACK]
async fn forward_stdout_events(
    mut reader: tokio::io::BufReader<tokio::process::ChildStdout>,
    events: tokio::sync::mpsc::UnboundedSender<String>,
    sidecar: String,
) {
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if let Some(event) = line.trim().strip_prefix("SHARPLSP-EVENT ") {
            debug!(sidecar = %sidecar, event = %event, "Sidecar event");
            if events.send(event.to_string()).is_err() {
                return;
            }
        }
    }
}

/// Response budget for a sidecar method. `workspace/open` legitimately runs a
/// full `MSBuild` design-time build, and warming one large project a full check;
/// anything else past two minutes is wedged. `[SIDECAR-IPC-TIMEOUT]`
fn request_budget(method: &str) -> Duration {
    if method == "workspace/open" || method == warm_up::WARM_UP {
        WORKSPACE_OPEN_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    }
}

/// Background health monitoring loop — pings the sidecar periodically.
///
/// Skips health checks when the transport lock is held by an in-flight
/// request. A busy lock proves the sidecar is alive (we are actively
/// communicating with it). Waiting for the lock would cause false
/// timeouts that kill the sidecar during slow operations like
/// workspace/open.
async fn health_loop(sidecar: Arc<SidecarManager>) -> ! {
    loop {
        tokio::time::sleep(PING_INTERVAL).await;

        // If the transport lock is held, a request is in-flight — skip.
        let Ok(guard) = sidecar.transport.try_lock() else {
            continue;
        };

        // No connection yet — nothing to check.
        if guard.is_none() {
            drop(guard);
            continue;
        }
        drop(guard);

        let checked = sidecar.connection();
        if sidecar.health_check().await.is_err() {
            sidecar.handle_crash(checked).await;
        }
    }
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "manager_path_tests.rs"]
mod path_tests;
