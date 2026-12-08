//! Connection-owned pull state and refresh. [DIAG-ARCHITECTURE-SALSA]

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use lsp_server::{Message, Request, RequestId};
use lsp_types::{ClientCapabilities, Uri};
use lspkit_server::pull::{AnalysisError, PullStore};
use tracing::warn;

use crate::config::DiagnosticsConfig;
use crate::sidecar::manager::SidecarManager;

/// The sole session; computed values live only in its Salsa database.
static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
/// Monotonic token coalescing refresh requests.
static REFRESH: AtomicU64 = AtomicU64::new(0);
/// Protocol mode is read from async engine callbacks without blocking their workers.
static PULL: AtomicBool = AtomicBool::new(false);
/// Compilers still loading a selected solution.
static LOADS: AtomicUsize = AtomicUsize::new(0);

/// Per-connection compiler query state and effective policy.
struct Session {
    /// The native input monitor follows the active compiler workspace.
    inputs: super::monitor::InputMonitor,
    /// Internal input events share the serialized LSP request queue.
    inbound: Option<crossbeam_channel::Sender<Message>>,
    /// Semantic engines receive live analyzer configuration changes.
    engines: Vec<Arc<SidecarManager>>,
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
        engines: sidecars.into_iter().flatten().map(Arc::clone).collect(),
        workspace: None,
        workspace_generation: 0,
        store: PullStore::new_cancellable(analyzer),
        pull: supports_pull(capabilities),
        refresh: supports_refresh(capabilities),
        config: config.clone(),
        sender,
        runtime,
    };
    let slot = SESSION.get_or_init(|| Mutex::new(None));
    let mut current = slot
        .lock()
        .map_err(|error| anyhow::anyhow!("diagnostics session lock poisoned: {error}"))?;
    anyhow::ensure!(current.is_none(), "diagnostics session already initialized");
    *current = Some(session);
    drop(current);
    PULL.store(supports_pull(capabilities), Ordering::Release);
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
pub fn is_pull() -> bool {
    PULL.load(Ordering::Acquire)
}

/// Effective policy; standalone protocol publications use defaults before session creation.
pub fn configuration() -> Result<DiagnosticsConfig> {
    let Some(slot) = SESSION.get() else {
        return Ok(DiagnosticsConfig::default());
    };
    let current = slot
        .lock()
        .map_err(|error| anyhow::anyhow!("diagnostics session poisoned: {error}"))?;
    Ok(current
        .as_ref()
        .map_or_else(DiagnosticsConfig::default, |session| session.config.clone()))
}

/// Record the workspace request before asynchronous opening, so old completions cannot replace it.
pub fn select_workspace(target: &str) -> Result<()> {
    select_workspace_with_generation(target).map(|_| ())
}

/// Record the selection and return the generation its async opens must check.
///
/// Selecting the workspace already selected — the editor's pick of the solution
/// the host opened at startup — keeps its generation, its diagnostics and the
/// semantic memo: nothing it computed is stale. [PERF-PROGRESSIVE-LOAD]
pub(crate) fn select_workspace_with_generation(target: &str) -> Result<u64> {
    with_session(|session| {
        let same = session
            .workspace
            .as_deref()
            .is_some_and(|held| crate::paths::native_paths_equal(held, target));
        if same {
            return Ok(session.workspace_generation);
        }
        session.workspace = Some(target.to_owned());
        session.workspace_generation = session.workspace_generation.wrapping_add(1);
        crate::semantic_memo::memo().invalidate();
        session.store.invalidate();
        if let Some(inbound) = &session.inbound {
            session.inputs.replace(target, &session.runtime, inbound)?;
        }
        Ok(session.workspace_generation)
    })
}

/// The current selection token. A startup load captures it before it is spawned.
pub(crate) fn workspace_generation() -> Result<u64> {
    with_session(|session| Ok(session.workspace_generation))
}

/// Whether an async open still belongs to the current selection.
pub(crate) fn is_current_workspace(generation: u64) -> bool {
    workspace_generation().is_ok_and(|current| current == generation)
}

/// Connect native filesystem inputs once the foreground dispatch queue exists.
pub fn connect_inputs(
    inbound: crossbeam_channel::Sender<Message>,
    cancellation: lspkit_server::CancellationHandle,
) -> Result<()> {
    with_session(|session| {
        session.inputs.connect(cancellation);
        if let Some(target) = &session.workspace {
            session.inputs.replace(target, &session.runtime, &inbound)?;
        }
        session.inbound = Some(inbound);
        Ok(())
    })
}

/// The foreground dispatch queue, once the connection has created it.
pub(super) fn inbound() -> Result<Option<crossbeam_channel::Sender<Message>>> {
    with_session(|session| Ok(session.inbound.clone()))
}

/// The actual selected solution can live outside the editor's workspace folder.
pub fn workspace() -> Result<Option<String>> {
    with_session(|session| Ok(session.workspace.clone()))
}

/// Replace validated policy and refresh affected reports.
pub fn configure(config: &DiagnosticsConfig) -> Result<()> {
    with_session(|session| {
        session.store.invalidate();
        session.config = config.clone();
        session.runtime.block_on(async {
            for engine in &session.engines {
                crate::workspace_open::configure_diagnostics(
                    engine,
                    config.analyzers_enabled,
                    config.auto_restore_on_open,
                )
                .await?;
            }
            Ok::<(), anyhow::Error>(())
        })?;
        Ok(())
    })?;
    invalidate()
}

/// A compiler `WorkspaceChanged` refreshes future snapshots without superseding
/// in-flight pulls, which complete against their own. [DIAG-ANALYSIS-CANCELLATION]
pub fn engine_changed() {
    refresh_after(PullStore::engine_changed);
}

/// A compiler began loading a selected solution. Until it finishes, a refusal
/// describes the inputs being replaced and is never settled. [DIAG-TRUTH-GUARANTEES]
pub fn load_started() {
    let _ = LOADS.fetch_add(1, Ordering::AcqRel);
}

/// A compiler finished loading a selected solution, successfully or not. The
/// revision moves first, so a refusal computed during the load can never reply
/// as settled in the gap before the load's own invalidation. [DIAG-TRUTH-GUARANTEES]
pub async fn load_finished() {
    // The previous solution's documents are released, not just invalidated. (#566)
    match tokio::task::spawn_blocking(release).await {
        Ok(Err(error)) => warn!(%error, "Diagnostic inputs not invalidated after a solution load"),
        Err(error) => warn!(%error, "Diagnostic load completion task failed"),
        Ok(Ok(())) => {}
    }
    // Invalidation completes before the load can appear settled.
    if LOADS
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
        .is_err()
    {
        tracing::debug!("Load finished with no load counted");
    }
}

/// Whether any compiler is still loading a selected solution.
pub fn loading() -> bool {
    LOADS.load(Ordering::Acquire) > 0
}

/// A compiler that finished loading the selected workspace replaces the snapshot a
/// pull enumerated while it loaded, so in-flight pulls are superseded and retried.
/// [DIAG-IPC-INITIALIZED] [DIAG-ANALYSIS-CANCELLATION]
pub fn engine_loaded() {
    refresh_after(PullStore::invalidate);
}

/// Compiler callbacks never block Tokio's reader workers behind a synchronous Salsa query.
fn refresh_after(operation: fn(&PullStore)) {
    drop(tokio::task::spawn_blocking(move || {
        if let Err(error) = change_store(unfailing(operation)).and_then(|()| refresh_inputs()) {
            warn!(%error, "Compiler diagnostic inputs could not refresh");
        }
    }));
}

/// Enumerate current compiler inputs without holding the session lock across IPC.
fn refresh_inputs() -> Result<()> {
    let (runtime, engines, revision) = with_session(|session| {
        Ok((
            session.runtime.clone(),
            session.engines.clone(),
            session.store.revision(),
        ))
    })?;
    let documents = runtime.block_on(super::documents([engines.first(), engines.get(1)]))?;
    watch_documents(&documents, revision)
}

/// An obsolete query cannot attach previous workspace inputs to the current monitor.
pub(super) fn watch_documents(
    documents: &[super::DiagnosticDocument],
    revision: u64,
) -> Result<()> {
    with_session(|session| {
        if session.store.revision() != revision {
            return Ok(());
        }
        if let Some(inbound) = &session.inbound {
            let roots = super::document_roots(documents);
            session.inputs.follow(roots, &session.runtime, inbound)?;
        }
        Ok(())
    })
}

/// Invalidate dependencies after a completed compiler-workspace mutation.
pub fn begin_change() {
    if let Err(error) = invalidate() {
        warn!(%error, "Diagnostic input mutation could not invalidate old snapshots");
    }
}

/// A closed document's Salsa input and memo are released, not just invalidated;
/// otherwise every document ever pulled stays resident for the host's life.
/// Every other open document's memo stays warm; the semantic memo, stale once
/// any input moves, is dropped whole. [LSPKIT-MEM-ADOPT] (#566)
pub fn release_closed(uri: &Uri) {
    crate::semantic_memo::memo().release();
    if let Err(error) = change_store(|store| Ok(store.forget(uri.as_str())?)) {
        warn!(%error, uri = uri.as_str(), "Closed document diagnostic memo could not be released");
    }
}

/// Drop every Salsa input and memo; the next pulls recompute what is still live.
fn release() -> Result<()> {
    crate::semantic_memo::memo().release();
    change_store(|store| Ok(store.clear()?))
}

/// Apply one store change and retain the standard debounced refresh.
fn change_store(operation: impl FnOnce(&PullStore) -> Result<()>) -> Result<()> {
    // Every input a diagnostic depends on is one a semantic answer depends on:
    // documents, the solution and the compiler's own state. [REFERENCES-SALSA]
    crate::semantic_memo::memo().invalidate();
    operation(&store()?)?;
    with_session(|session| {
        schedule_refresh(session);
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
pub fn invalidate() -> Result<()> {
    change_store(unfailing(PullStore::invalidate))
}

/// Clone query ownership without holding the session lock during compiler work.
pub fn store() -> Result<PullStore> {
    with_session(|session| Ok(session.store.clone()))
}

/// Report poisoned/unavailable state instead of fabricating clean diagnostics.
fn with_session<T>(operation: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    let session = SESSION.get().context("diagnostics session unavailable")?;
    let mut session = session
        .lock()
        .map_err(|error| anyhow::anyhow!("diagnostics session poisoned: {error}"))?;
    operation(session.as_mut().context("diagnostics session stopped")?)
}

/// Release query/transport references before the LSP writer thread is joined.
pub fn shutdown() -> Result<()> {
    let _revision = REFRESH.fetch_add(1, Ordering::SeqCst);
    if let Some(session) = SESSION.get() {
        let mut session = session
            .lock()
            .map_err(|error| anyhow::anyhow!("diagnostic shutdown lock poisoned: {error}"))?;
        let _session = session.take();
    }
    PULL.store(false, Ordering::Release);
    LOADS.store(0, Ordering::Release);
    Ok(())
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
fn schedule_refresh(session: &Session) {
    if !session.pull || !session.refresh {
        return;
    }
    let revision = REFRESH.fetch_add(1, Ordering::SeqCst).saturating_add(1);
    let sender = session.sender.clone();
    let delay = Duration::from_millis(session.config.refresh_debounce_ms);
    drop(session.runtime.spawn(async move {
        tokio::time::sleep(delay).await;
        if REFRESH.load(Ordering::SeqCst) != revision {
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
mod load_completion_tests {
    use super::*;
    use anyhow::{anyhow, ensure};
    use std::time::{Duration, Instant};

    /// [DIAG-ARCHITECTURE-SALSA] A stopped connection can establish a fresh session.
    #[test]
    fn diagnostics_session_reinitializes_after_shutdown() -> Result<()> {
        shutdown()?;
        let runtime = tokio::runtime::Runtime::new()?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let capabilities = ClientCapabilities::default();
        let config = DiagnosticsConfig::default();
        initialize(
            &capabilities,
            &config,
            &runtime,
            [None, None],
            sender.clone(),
        )?;
        shutdown()?;
        initialize(&capabilities, &config, &runtime, [None, None], sender)?;
        ensure!(
            store().is_ok(),
            "replacement connection owns a usable store"
        );
        shutdown()
    }

    /// [DIAG-ARCHITECTURE-SALSA] Shutdown cannot leak the old connection's mode or loads.
    #[test]
    fn diagnostics_shutdown_clears_connection_state() -> Result<()> {
        shutdown()?;
        let runtime = tokio::runtime::Runtime::new()?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let capabilities: ClientCapabilities =
            serde_json::from_value(serde_json::json!({"textDocument":{"diagnostic":{}}}))?;
        let config = DiagnosticsConfig::default();
        initialize(&capabilities, &config, &runtime, [None, None], sender)?;
        load_started();
        ensure!(
            is_pull(),
            "the first connection negotiated pull diagnostics"
        );
        shutdown()?;
        ensure!(
            !loading(),
            "stopped compiler loads cannot outlive the connection"
        );
        ensure!(!is_pull(), "the old connection's pull mode is discarded");
        ensure!(configuration().is_ok(), "stopped state uses default policy");
        Ok(())
    }

    /// [DIAG-TRUTH-GUARANTEES] #561: a held session cannot stall Tokio's timer worker.
    #[test]
    fn load_completion_does_not_block_a_tokio_worker() -> Result<()> {
        let session = SESSION.get_or_init(|| Mutex::new(None));
        let (locked, ready) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || -> Result<()> {
            let _guard = session
                .lock()
                .map_err(|poisoned| anyhow!("test session mutex poisoned: {poisoned}"))?;
            locked.send(())?;
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        });
        ready.recv()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?;
        let elapsed = runtime.block_on(async {
            load_started();
            let started = Instant::now();
            let completion = tokio::spawn(async { load_finished().await });
            tokio::time::sleep(Duration::from_millis(20)).await;
            let elapsed = started.elapsed();
            completion.await.map(|()| elapsed)
        })?;
        holder
            .join()
            .map_err(|panic| anyhow!("test holder panicked: {panic:?}"))??;
        ensure!(
            elapsed < Duration::from_millis(100),
            "Tokio timer stalled for {elapsed:?}"
        );
        Ok(())
    }
}
