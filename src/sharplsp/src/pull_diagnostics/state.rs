//! Connection-owned pull state and refresh. [DIAG-ARCHITECTURE-SALSA]

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use lsp_server::{Message, Request, RequestId};
use lsp_types::{ClientCapabilities, Uri};
use lspkit_server::pull::{AnalysisError, PullStore};
use tracing::warn;

use crate::config::DiagnosticsConfig;
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::signal::Signal;

/// The pull model's part of the host's state. [SHARPLSP-ARCHITECTURE-STATE]
#[derive(Default)]
pub(crate) struct Pull {
    /// The connection's session; computed values live only in its Salsa database.
    session: Signal<Option<Session>>,
    /// Monotonic token coalescing refresh requests.
    refreshes: Signal<u64>,
    /// Protocol mode, read from engine callbacks without waiting on the session.
    exclusive: Signal<bool>,
    /// Compilers still loading a selected solution.
    loads: Signal<usize>,
    /// Requests the reader registered that no dispatch has adopted yet.
    pub(super) queued: Signal<super::requests::queued::Queued>,
    /// The worker applying watched-file batches.
    pub(super) reloads: Signal<Option<super::changes::ReloadWorker>>,
}

/// Per-connection compiler query state and effective policy.
struct Session {
    /// The native input monitor follows the active compiler workspace.
    inputs: super::monitor::InputMonitor,
    /// Internal input events share the serialized LSP request queue.
    inbound: Option<crossbeam_channel::Sender<Message>>,
    /// Weak protocol control used when a rescan proves compiler inputs changed (#694).
    cancellation: Option<lspkit_server::CancellationHandle>,
    /// Semantic engines receive live analyzer configuration changes.
    engines: Vec<Arc<SidecarManager>>,
    /// One turnstile per engine: its policy pushes pass one at a time, so the
    /// last to send reads the latest policy. [DIAG-CONFIG] (#723)
    pushes: Vec<Arc<tokio::sync::Mutex<()>>>,
    /// Last explicitly requested compiler workspace, independent of editor root.
    workspace: Option<String>,
    /// Token for async loads started by the current workspace selection.
    workspace_generation: u64,
    /// Salsa owns diagnostic result reuse.
    store: PullStore,
    /// Modern clients receive pulls exclusively.
    pull: bool,
    /// The client declared the refresh request.
    refresh: bool,
    /// Validated runtime policy.
    config: DiagnosticsConfig,
    /// Refresh request sink.
    sender: crossbeam_channel::Sender<Message>,
    /// Executor for debounce timers.
    runtime: tokio::runtime::Handle,
}

/// Initialize before workspace opens and request dispatch.
pub fn initialize(
    host: &Host,
    capabilities: &ClientCapabilities,
    config: &DiagnosticsConfig,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    sender: crossbeam_channel::Sender<Message>,
) -> Result<()> {
    let runtime = runtime.handle().clone();
    let analyzer = analyzer(runtime.clone(), sidecars);
    let session = Session {
        inputs: super::monitor::InputMonitor::default(),
        inbound: None,
        cancellation: None,
        engines: sidecars.into_iter().flatten().map(Arc::clone).collect(),
        pushes: sidecars
            .into_iter()
            .flatten()
            .map(|_| Arc::default())
            .collect(),
        workspace: None,
        workspace_generation: 0,
        store: PullStore::new_cancellable(analyzer),
        pull: supports_pull(capabilities),
        refresh: supports_refresh(capabilities),
        config: config.clone(),
        sender,
        runtime,
    };
    host.pull.session.update(|current| {
        anyhow::ensure!(current.is_none(), "diagnostics session already initialized");
        *current = Some(session);
        Ok(())
    })?;
    let _previous = host.pull.exclusive.set(supports_pull(capabilities));
    Ok(())
}

/// Prefer explicit pull support, even when the client also supports push.
pub fn supports_pull(capabilities: &ClientCapabilities) -> bool {
    capabilities
        .text_document
        .as_ref()
        .is_some_and(|document| document.diagnostic.is_some())
}

/// Whether this connection negotiates pull exclusively.
pub fn is_pull(host: &Host) -> bool {
    host.pull.exclusive.get()
}

/// Effective policy; standalone protocol publications use defaults before session creation.
pub fn configuration(host: &Host) -> DiagnosticsConfig {
    host.pull.session.read(|session| {
        session
            .as_ref()
            .map_or_else(DiagnosticsConfig::default, |session| session.config.clone())
    })
}

/// Record the workspace request before asynchronous opening, so old completions cannot replace it.
pub fn select_workspace(host: &Host, target: &str) -> Result<()> {
    select_workspace_with_generation(host, target).map(|_| ())
}

/// Record the selection and return the generation its async opens must check.
///
/// Selecting the workspace already selected — the editor's pick of the solution
/// the host opened at startup — keeps its generation, its diagnostics and the
/// semantic memo: nothing it computed is stale. [PERF-PROGRESSIVE-LOAD]
pub(crate) fn select_workspace_with_generation(host: &Host, target: &str) -> Result<u64> {
    let (generation, wake) = with_session(host, |session| {
        if session
            .workspace
            .as_deref()
            .is_some_and(|held| crate::paths::native_paths_equal(held, target))
        {
            return Ok((session.workspace_generation, Vec::new()));
        }
        if let Some(inbound) = &session.inbound {
            session
                .inputs
                .replace(target, host, &session.runtime, inbound)?;
        }
        session.workspace = Some(target.to_owned());
        session.workspace_generation = session.workspace_generation.wrapping_add(1);
        host.memo.invalidate();
        session.store.invalidate();
        Ok((session.workspace_generation, session.engines.clone()))
    })?;
    for engine in &wake {
        engine.wake_open_waiters();
    }
    Ok(generation)
}

/// The current selection token. A startup load captures it before it is spawned.
pub(crate) fn workspace_generation(host: &Host) -> Result<u64> {
    with_session(host, |session| Ok(session.workspace_generation))
}

/// Whether an async open still belongs to the current selection.
pub(crate) fn is_current_workspace(host: &Host, generation: u64) -> bool {
    workspace_generation(host).is_ok_and(|current| current == generation)
}

/// Connect native filesystem inputs once the foreground dispatch queue exists.
pub fn connect_inputs(
    host: &Host,
    inbound: crossbeam_channel::Sender<Message>,
    cancellation: lspkit_server::CancellationHandle,
) -> Result<()> {
    with_session(host, |session| {
        session.cancellation = Some(cancellation);
        if let Some(target) = &session.workspace {
            session
                .inputs
                .replace(target, host, &session.runtime, &inbound)?;
        }
        session.inbound = Some(inbound);
        Ok(())
    })
}

/// Supersede every in-flight diagnostic and semantic request once a rescan
/// confirms a compiler's inputs changed on disk (#694).
pub(super) fn supersede_all(host: &Host) {
    if let Ok(Some(cancellation)) = with_session(host, |session| Ok(session.cancellation.clone())) {
        cancellation.supersede_all();
    }
}

/// The foreground dispatch queue, once the connection has created it.
pub(super) fn inbound(host: &Host) -> Result<Option<crossbeam_channel::Sender<Message>>> {
    with_session(host, |session| Ok(session.inbound.clone()))
}

/// The actual selected solution can live outside the editor's workspace folder.
pub fn workspace(host: &Host) -> Result<Option<String>> {
    with_session(host, |session| Ok(session.workspace.clone()))
}

/// Replace validated policy and refresh affected reports. Each compiler is sent
/// the policy on its own: one busy loading a solution never holds the session
/// every pull needs, the caller, or the other compiler. [DIAG-CONFIG] (#723)
pub fn configure(host: &Host, config: &DiagnosticsConfig) -> Result<()> {
    let (pushes, runtime) = with_session(host, |session| {
        session.store.invalidate();
        session.config = config.clone();
        let pushes: Vec<_> = session
            .engines
            .iter()
            .cloned()
            .zip(session.pushes.iter().cloned())
            .collect();
        Ok((pushes, session.runtime.clone()))
    })?;
    for (engine, turn) in pushes {
        drop(runtime.spawn(push_policy(engine, turn)));
    }
    invalidate(host)
}

/// Send `engine` the live policy once its previous push is done, then refresh
/// the reports it analyzes under it.
async fn push_policy(engine: Arc<SidecarManager>, turn: Arc<tokio::sync::Mutex<()>>) {
    let _turn = turn.lock().await;
    let config = configuration(engine.host());
    let pushed = crate::workspace_open::configure_diagnostics(
        &engine,
        config.analyzers_enabled,
        config.auto_restore_on_open,
    )
    .await;
    match pushed {
        Ok(()) => refresh_after(engine.host(), PullStore::invalidate),
        Err(error) => warn!(sidecar = %engine.name(), %error, "Diagnostic policy not applied"),
    }
}

/// A compiler `WorkspaceChanged` refreshes future snapshots without superseding
/// in-flight pulls, which complete against their own. [DIAG-ANALYSIS-CANCELLATION]
pub fn engine_changed(host: &Host) {
    refresh_after(host, PullStore::engine_changed);
}

/// A compiler began loading a selected solution. Until it finishes, a refusal
/// describes the inputs being replaced and is never settled. [DIAG-TRUTH-GUARANTEES]
pub fn load_started(host: &Host) {
    host.pull
        .loads
        .update(|loads| *loads = loads.saturating_add(1));
}

/// Roll back `count` announced loads if selection failed before spawning them.
pub(crate) fn load_aborted(host: &Host, count: usize) {
    host.pull
        .loads
        .update(|loads| *loads = loads.saturating_sub(count));
}

/// A compiler finished loading a selected solution, successfully or not. The
/// revision moves first, so a refusal computed during the load can never reply
/// as settled in the gap before the load's own invalidation. [DIAG-TRUTH-GUARANTEES]
pub async fn load_finished(host: &Host) {
    let releasing = host.clone();
    // The previous solution's documents are released, not just invalidated. (#566)
    match tokio::task::spawn_blocking(move || release(&releasing)).await {
        Ok(Err(error)) => warn!(%error, "Diagnostic inputs not invalidated after a solution load"),
        Err(error) => warn!(%error, "Diagnostic load completion task failed"),
        Ok(Ok(())) => {}
    }
    // Invalidation completes before the load can appear settled.
    load_aborted(host, 1);
}

/// Whether any compiler is still loading a selected solution.
pub fn loading(host: &Host) -> bool {
    host.pull.loads.get() > 0
}

/// A compiler that finished loading the selected workspace replaces the snapshot a
/// pull enumerated while it loaded, so in-flight pulls are superseded and retried.
/// [DIAG-IPC-INITIALIZED] [DIAG-ANALYSIS-CANCELLATION]
pub fn engine_loaded(host: &Host) {
    refresh_after(host, PullStore::invalidate);
}

/// Compiler callbacks never block Tokio's reader workers behind a synchronous Salsa query.
fn refresh_after(host: &Host, operation: fn(&PullStore)) {
    let host = host.clone();
    drop(tokio::task::spawn_blocking(move || {
        if let Err(error) =
            change_store(&host, unfailing(operation)).and_then(|()| refresh_inputs(&host))
        {
            warn!(%error, "Compiler diagnostic inputs could not refresh");
        }
    }));
}

/// Enumerate current compiler inputs without holding the session lock across IPC.
fn refresh_inputs(host: &Host) -> Result<()> {
    let (runtime, engines, revision) = with_session(host, |session| {
        Ok((
            session.runtime.clone(),
            session.engines.clone(),
            session.store.revision(),
        ))
    })?;
    let documents = runtime.block_on(super::documents([engines.first(), engines.get(1)]))?;
    watch_documents(host, &documents, revision)
}

/// An obsolete query cannot attach previous workspace inputs to the current monitor.
pub(super) fn watch_documents(
    host: &Host,
    documents: &[super::DiagnosticDocument],
    revision: u64,
) -> Result<()> {
    with_session(host, |session| {
        if session.store.revision() != revision {
            return Ok(());
        }
        if let Some(inbound) = &session.inbound {
            let roots = super::document_roots(documents);
            session
                .inputs
                .follow(roots, host, &session.runtime, inbound)?;
        }
        Ok(())
    })
}

/// Invalidate dependencies after a completed compiler-workspace mutation.
pub fn begin_change(host: &Host) {
    if let Err(error) = invalidate(host) {
        warn!(%error, "Diagnostic input mutation could not invalidate old snapshots");
    }
}

/// A closed document's Salsa input and memo are released, not just invalidated;
/// otherwise every document ever pulled stays resident for the host's life.
/// Every other open document's memo stays warm; the semantic memo, stale once
/// any input moves, is dropped whole. [LSPKIT-MEM-ADOPT] (#566)
pub fn release_closed(host: &Host, uri: &Uri) {
    host.memo.release();
    if let Err(error) = change_store(host, |store| Ok(store.forget(uri.as_str())?)) {
        warn!(%error, uri = uri.as_str(), "Closed document diagnostic memo could not be released");
    }
}

/// Drop every Salsa input and memo; the next pulls recompute what is still live.
fn release(host: &Host) -> Result<()> {
    host.memo.release();
    change_store(host, |store| Ok(store.clear()?))
}

/// Apply one store change and retain the standard debounced refresh.
fn change_store(host: &Host, operation: impl FnOnce(&PullStore) -> Result<()>) -> Result<()> {
    // Every input a diagnostic depends on is one a semantic answer depends on:
    // documents, the solution and the compiler's own state. [REFERENCES-SALSA]
    host.memo.invalidate();
    operation(&store(host)?)?;
    with_session(host, |session| {
        schedule_refresh(host, session);
        Ok(())
    })
}

/// Lift a store operation that cannot fail into the fallible change shape.
fn unfailing(operation: fn(&PullStore)) -> impl FnOnce(&PullStore) -> Result<()> {
    move |store| {
        operation(store);
        Ok(())
    }
}

/// Invalidate dependencies after a completed compiler-workspace mutation.
pub fn invalidate(host: &Host) -> Result<()> {
    change_store(host, unfailing(PullStore::invalidate))
}

/// Clone query ownership without holding the session lock during compiler work.
pub fn store(host: &Host) -> Result<PullStore> {
    with_session(host, |session| Ok(session.store.clone()))
}

/// Report poisoned/unavailable state instead of fabricating clean diagnostics.
fn with_session<T>(host: &Host, operation: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    host.pull.session.update(|session| {
        operation(
            session
                .as_mut()
                .context("no diagnostics session is running")?,
        )
    })
}

/// Release query/transport references before the LSP writer thread is joined.
pub fn shutdown(host: &Host) {
    let _revision = host.pull.refreshes.advance();
    drop(host.pull.reloads.set(None));
    drop(host.pull.session.set(None));
    let _was_pull = host.pull.exclusive.set(false);
    let _unfinished = host.pull.loads.set(0);
}

/// Whether standard diagnostic refresh requests are accepted.
fn supports_refresh(capabilities: &ClientCapabilities) -> bool {
    capabilities
        .workspace
        .as_ref()
        .and_then(|workspace| workspace.diagnostic.as_ref())
        .and_then(|diagnostic| diagnostic.refresh_support)
        == Some(true)
}

/// Coalesce workspace edits without retaining diagnostic values.
fn schedule_refresh(host: &Host, session: &Session) {
    if !session.pull || !session.refresh {
        return;
    }
    let revision = host.pull.refreshes.advance();
    let host = host.clone();
    let sender = session.sender.clone();
    let delay = Duration::from_millis(session.config.refresh_debounce_ms);
    drop(session.runtime.spawn(async move {
        tokio::time::sleep(delay).await;
        if host.pull.refreshes.get() != revision {
            return;
        }
        let request = Request::new(
            RequestId::from(format!("diagnostics-refresh-{revision}")),
            "workspace/diagnostic/refresh".to_owned(),
            serde_json::Value::Null,
        );
        if let Err(error) = sender.send(Message::Request(request)) {
            warn!(%error, "Diagnostics refresh connection closed");
        }
    }));
}

/// URI routing and IPC stay in the host; the shared query is engine agnostic.
fn analyzer(
    runtime: tokio::runtime::Handle,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
) -> lspkit_server::pull::CancellableAnalyzer {
    let [csharp, fsharp] = sidecars.map(|sidecar| sidecar.map(Arc::clone));
    Arc::new(move |raw, cancel| {
        let uri = raw
            .parse::<lsp_types::Uri>()
            .map_err(|error| AnalysisError(error.to_string()))?;
        let path = crate::paths::uri_to_path(uri.as_str())
            .map_err(|error| AnalysisError(error.to_string()))?;
        let sidecar = if crate::paths::is_fsharp_diagnostic_input(&path) {
            fsharp.as_ref()
        } else {
            csharp.as_ref()
        };
        let sidecar = sidecar
            .ok_or_else(|| AnalysisError("requested compiler engine unavailable".to_owned()))?;
        runtime
            .block_on(crate::diagnostics::fetch_from_sidecar(
                sidecar,
                &path,
                Some(cancel),
            ))
            .map(Arc::new)
            .map_err(|error| AnalysisError(format!("{error:#}")))
    })
}

#[cfg(test)]
#[path = "release_tests.rs"]
mod release_tests;

#[cfg(test)]
#[path = "written_tests.rs"]
mod written_tests;

#[cfg(test)]
#[path = "load_completion_tests.rs"]
mod load_completion_tests;

#[cfg(test)]
#[path = "configure_tests.rs"]
mod configure_tests;
