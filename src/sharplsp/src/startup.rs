//! Server start-up and shutdown phases, in the order `run_server` calls them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use lsp_server::{Connection, Message};
use lsp_types::{ClientCapabilities, InitializeParams};
use tracing::{info, warn};

use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::workspace_open::OpenFollowUp;

use crate::{
    HostServices, capabilities, config, configuration, diagnostics, host_services, nuget, paths,
    pull_diagnostics, target_framework, workspace_open,
};

/// Answer `initialize` by hand: capabilities depend on what the client itself
/// supports, so `Connection::initialize` is not used.
pub(crate) fn initialize_connection(
    host: &Host,
    connection: &Connection,
) -> Result<InitializeParams> {
    let (initialize_id, raw_params) = connection.initialize_start()?;
    let init_params: InitializeParams = lspkit_server::capabilities::decode_initialize(raw_params)
        .context("deserialize InitializeParams")?;
    let server_capabilities = capabilities::build(&init_params.capabilities);
    target_framework::remember_client(host, &init_params.capabilities);
    let active_file = init_params
        .initialization_options
        .as_ref()
        .and_then(|options| options.get("activeFile"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    host.set_active_document(active_file);
    let trusted = init_params
        .initialization_options
        .as_ref()
        .and_then(|options| options.get("workspaceTrusted"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    host.set_workspace_trusted(trusted);
    info!(
        workspace_trusted = host.workspace_trusted.get(),
        "Workspace trust initialized"
    );
    let capabilities_json = serde_json::json!({
        "capabilities": serde_json::to_value(server_capabilities).context("serialize capabilities")?,
    });
    connection.initialize_finish(initialize_id, capabilities_json)?;
    Ok(init_params)
}

/// The workspace root, converted through the same RFC 8089 parser as every
/// other file path so Windows drive letters and percent-encoding resolve
/// correctly; a naive scheme trim yields `/C:/…`, a root the sidecar cannot
/// load (#110).
pub(crate) fn resolve_workspace_root(init_params: &InitializeParams) -> Option<PathBuf> {
    init_params
        .workspace_folders
        .as_ref()
        .and_then(|folders| folders.first())
        .and_then(|folder| paths::uri_to_path(folder.uri.as_str()).ok())
        .or_else(|| {
            #[expect(
                deprecated,
                reason = "InitializeParams.root_uri is deprecated upstream but LSP 3.17 keeps it as the fallback when workspaceFolders is absent"
            )]
            let root = init_params.root_uri.as_ref();
            root.and_then(|uri| paths::uri_to_path(uri.as_str()).ok())
        })
        .map(PathBuf::from)
}

/// Where this session's configuration was read from, and what it says.
pub(crate) struct SessionConfig {
    /// The root configuration was discovered from: the first workspace folder,
    /// else the process's current directory (single-file mode); `None` when
    /// neither exists.
    pub(crate) root: Option<PathBuf>,
    /// Stands in for a root when none is known (single-file mode): used solely
    /// for IPC and profiler paths — the actual workspace path is sent via
    /// workspace/open once the first file opens.
    pub(crate) fallback_root: PathBuf,
    /// The configuration service answering later configuration changes.
    pub(crate) configuration: configuration::Configuration,
    /// The configuration applied at start-up.
    pub(crate) config: config::SharpLspConfig,
}

/// Load the session's configuration. Single-file mode still honours a
/// `sharplsp.toml`: discovery falls back to the process's current directory,
/// which is the directory the editor launched the server in. Opening one file
/// inside a configured tree must not silently ignore that tree's configuration
/// just because no workspace folder was sent ([SCRIPT-DETECT]). The editor's
/// settings arrive as `initializationOptions` before any workspace opens, so
/// a solution chosen there loads first time.
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
pub(crate) fn load_configuration(
    workspace_root: Option<&Path>,
    options: Option<&serde_json::Value>,
) -> Result<SessionConfig> {
    let root = workspace_root
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok());
    let fallback_root = std::env::temp_dir();
    let configuration = configuration::Configuration::initialized(
        root.clone().unwrap_or_else(|| fallback_root.clone()),
        options,
    );
    let config = if root.is_some() {
        configuration.config()?
    } else {
        info!("No workspace root or current directory — using default configuration");
        config::SharpLspConfig::default()
    };
    Ok(SessionConfig {
        root,
        fallback_root,
        configuration,
        config,
    })
}

/// The handles every start-up phase shares once the runtime exists.
pub(crate) struct HostHandles<'a> {
    /// The root of the host state.
    pub(crate) state: &'a Host,
    /// The async runtime the sidecar IPC and pumps run on.
    pub(crate) runtime: &'a tokio::runtime::Runtime,
    /// The client's outgoing message channel.
    pub(crate) sender: &'a crossbeam_channel::Sender<Message>,
    /// The C# sidecar manager, when C# is enabled.
    pub(crate) csharp: Option<&'a Arc<SidecarManager>>,
    /// The F# sidecar manager, when F# is enabled.
    pub(crate) fsharp: Option<&'a Arc<SidecarManager>>,
}

/// Start `start`'s sidecar under `root` when its language is enabled.
pub(crate) fn enabled_sidecar(
    host: &Host,
    enabled: bool,
    root: &Path,
    start: impl FnOnce(&Host, &Path) -> SidecarManager,
) -> Option<Arc<SidecarManager>> {
    enabled.then(|| Arc::new(start(host, root)))
}

/// Start pull-diagnostics state, the vulnerability advisory feed and the
/// sidecar event pumps.
pub(crate) fn start_diagnostic_pumps(
    handles: &HostHandles<'_>,
    capabilities: &ClientCapabilities,
    config: &config::SharpLspConfig,
) -> Result<()> {
    let host = handles.state;
    pull_diagnostics::state::initialize(
        host,
        capabilities,
        &config.diagnostics,
        handles.runtime,
        [handles.csharp, handles.fsharp],
        handles.sender.clone(),
    )?;
    nuget::vulnerability::configure(host, &config.nuget.vulnerabilities);
    pull_diagnostics::events::start(
        [handles.fsharp, handles.csharp],
        handles.runtime,
        handles.sender,
    );
    Ok(())
}

/// Eagerly open workspaces in sidecars when a workspace root is available.
/// Health monitoring must wait until workspace/open completes — otherwise the
/// health check can time out on the transport lock (held by workspace/open),
/// declare a false crash, and kill the sidecar before the solution is loaded.
/// When no workspace root exists (single-file mode), workspace/open is
/// deferred until the first `didOpen` notification.
/// An editor that will pick a solution skips the recursive folder open when
/// the root holds candidates. A project-only root still opens normally.
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] [PERF-PROGRESSIVE-LOAD].
pub(crate) fn open_workspaces(
    handles: &HostHandles<'_>,
    workspace_root: Option<&Path>,
    options: Option<&serde_json::Value>,
    config: &config::SharpLspConfig,
) -> Result<workspace_open::SolutionChoice> {
    let host = handles.state;
    let picker = workspace_open::client_picks_solution(options);
    let solution = workspace_open::SolutionChoice::new(
        workspace_root,
        workspace_open::client_solution(options),
        config,
        handles.sender,
        !picker,
    );
    let target = solution.diagnostics_target().map(PathBuf::as_path);
    if let Some(target) = target {
        pull_diagnostics::state::select_workspace(host, &target.to_string_lossy())?;
    }
    let picker_waits = picker
        && target == workspace_root
        && workspace_root.is_some_and(crate::workspace_targets::holds_solution);
    let targets = if picker_waits {
        [None, None]
    } else {
        solution.eager_targets(host)
    };
    start_eager_opens(handles, config, targets, solution.report());
    Ok(solution)
}

/// Tell both sidecars to open their eager targets; only the C# open reports
/// solution failures back to the client.
pub(crate) fn start_eager_opens(
    handles: &HostHandles<'_>,
    config: &config::SharpLspConfig,
    [csharp_target, fsharp_target]: [Option<&PathBuf>; 2],
    report: Option<&crossbeam_channel::Sender<Message>>,
) {
    workspace_open::start_sidecar(
        handles.csharp,
        csharp_target,
        OpenFollowUp::new(config, Some(handles.sender), report),
        handles.runtime,
    );
    workspace_open::start_sidecar(
        handles.fsharp,
        fsharp_target,
        OpenFollowUp::new(config, Some(handles.sender), None),
        handles.runtime,
    );
}

/// Mount the host services: the profiler and the verification engine under the
/// configuration root, else the fallback root in single-file mode.
pub(crate) fn start_host_services(
    session: SessionConfig,
    solution: workspace_open::SolutionChoice,
    connection: &Connection,
    handles: &HostHandles<'_>,
) -> HostServices {
    let profiler_root = session.root.as_deref().unwrap_or(&session.fallback_root);
    host_services(
        profiler_root,
        session.configuration,
        solution,
        &session.config,
        handles.state.workspace_trusted.get(),
        connection,
        handles.runtime,
    )
}

/// Discover build targets for every workspace folder so reactive test
/// discovery has something to watch from the first request.
pub(crate) fn watch_workspace_folders(
    init_params: &InitializeParams,
    services: &mut HostServices,
    handles: &HostHandles<'_>,
) {
    let Some(folders) = &init_params.workspace_folders else {
        return;
    };
    let targets: Vec<_> = folders
        .iter()
        .filter_map(|folder| paths::uri_to_path(folder.uri.as_str()).ok())
        .collect();
    services
        .builds
        .replace(&targets, handles.runtime, handles.sender);
}

/// Stop everything in order: the host services and sidecars, the diagnostics
/// state, the runtime, then the connection — so the writer thread's channel
/// closes and `io_threads.join()` completes.
pub(crate) fn shutdown_host(
    host: &Host,
    runtime: tokio::runtime::Runtime,
    services: HostServices,
    csharp_event_pump: Option<tokio::task::JoinHandle<()>>,
    compilers: [Option<&Arc<SidecarManager>>; 2],
    connection: Connection,
    io_threads: lsp_server::IoThreads,
) -> Result<()> {
    shutdown_services(&runtime, services, csharp_event_pump, compilers);
    pull_diagnostics::state::shutdown(host);
    drop(runtime);
    drop(connection);
    io_threads.join()?;
    info!("SharpLsp LSP shut down cleanly");
    Ok(())
}

/// Stop profiler sessions, then both sidecars: the profiler first so a session
/// never outlives the host ([PROFILER-SHARED-LIBRARY-HOST]). Consumes the
/// services: the profiler holds a clone of the connection's sender, and the
/// writer thread only exits once every clone is gone.
pub(crate) fn shutdown_services(
    runtime: &tokio::runtime::Runtime,
    services: HostServices,
    csharp_event_pump: Option<tokio::task::JoinHandle<()>>,
    [csharp, fsharp]: [Option<&Arc<SidecarManager>>; 2],
) {
    if let Some(event_pump) = csharp_event_pump {
        event_pump.abort();
    }
    services.profiler.shutdown(runtime);
    drop(services);
    // Shut down sidecars gracefully (in parallel to avoid doubling timeout).
    runtime.block_on(shutdown_sidecars(csharp, fsharp));
}

/// Shut down both language sidecars concurrently.
pub(crate) async fn shutdown_sidecars(
    csharp: Option<&Arc<SidecarManager>>,
    fsharp: Option<&Arc<SidecarManager>>,
) {
    let cs = async {
        if let Some(sidecar) = csharp {
            sidecar.shutdown().await;
        }
    };
    let fs = async {
        if let Some(sidecar) = fsharp {
            sidecar.shutdown().await;
        }
    };
    tokio::join!(cs, fs);
}

/// Republish provisional diagnostics as soon as the C# restore settles.
pub(crate) fn start_csharp_event_pump(
    sidecar: Option<&Arc<SidecarManager>>,
    runtime: &tokio::runtime::Runtime,
    sender: crossbeam_channel::Sender<Message>,
) -> Option<tokio::task::JoinHandle<()>> {
    let sidecar = sidecar?;
    let mut events = sidecar.take_event_receiver()?;
    let sidecar = Arc::clone(sidecar);
    Some(runtime.spawn(async move {
        while let Some(event) = events.recv().await {
            handle_csharp_event(&event, &sidecar, &sender).await;
        }
    }))
}

/// Converge provisional diagnostics for one C# restore-settled event.
pub(crate) async fn handle_csharp_event(
    event: &str,
    sidecar: &SidecarManager,
    sender: &crossbeam_channel::Sender<Message>,
) {
    let Some(path) = event.strip_prefix("diagnostics-settled ") else {
        return;
    };
    let Ok(uri) = paths::path_to_lsp_uri(path.trim()) else {
        warn!(path, "Sidecar settle event carried an invalid path");
        return;
    };
    diagnostics::converge_provisional(sidecar, sender, &uri, path.trim()).await;
}
