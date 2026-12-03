//! `SharpLsp` server — main entry point.
//!
//! Implements LSP 3.17 lifecycle over stdio using `lsp-server`.

mod build_monitor;
mod call_hierarchy;
mod capabilities;
mod client_requests;
mod code_actions;
mod code_lens;
mod config;
mod config_debug;
mod config_nuget;
mod configuration;
mod configuration_live;
mod cross_language;
mod diagnostic_publish;
mod diagnostics;
mod dispatch;
mod document_kind;
mod document_symbols;
mod folding;
// Formatting module is sequestered — not wired into the LSP server.
// Use CSharpier (C#) / Fantomas via Ionide (F#). See docs/formatting/README.md.
#[cfg(feature = "formatting")]
mod formatting;
mod handlers;
mod hierarchy;
mod hot_reload;
mod import_command;
mod inbound;
mod inlay_hints;
mod member_navigation;
mod notifications;
mod nuget;
mod paths;
mod postfix_completion;
mod profiler;
mod project_edit;
mod project_sources;
mod pull_diagnostics;
mod razor;
mod related_files;
mod semantic;
mod semantic_memo;
mod semantic_tokens;
mod service_notifications;
mod sidecar;
mod signature_help;
mod solution_load;
mod sort_members;
mod source_walk;
mod statement_stop;
mod syntax;
mod target_framework;
mod telemetry;
mod tree_sitter_parse;
mod type_hierarchy;
mod utils;
mod vfs;
mod workspace_open;
mod workspace_symbol_query;
mod workspace_symbols;
mod workspace_targets;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use lsp_server::{Connection, Message, Response};
use lsp_types::{
    ClientCapabilities, InitializeParams,
    notification::{DidOpenTextDocument, Notification as _},
};
use tracing::{error, info, warn};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::inbound::{SHUTDOWN_ANSWERED, diagnostic_requests, inbound_with_inputs};
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::{Trees, TsParsers};
use crate::vfs::Vfs;
use crate::workspace_open::OpenFollowUp;

/// Convert `lsp_server::ErrorCode` to `i32`.
///
/// `ErrorCode` is `#[repr(i32)]` but doesn't implement `Into<i32>`.
/// The `lsp-server` crate itself uses `as i32` for this conversion.
#[expect(
    clippy::as_conversions,
    reason = "lsp-server 0.10 ErrorCode is #[repr(i32)] with no as_i32/From; upstream casts `as i32` too"
)]
pub(crate) fn error_code_i32(code: lsp_server::ErrorCode) -> i32 {
    code as i32
}

fn main() -> ExitCode {
    // Implements [DIST-VERSION-OUTPUT] — Shipwright binary version contract.
    let spec = shipwright::VersionSpec {
        name: "sharplsp",
        version: env!("CARGO_PKG_VERSION"),
        kind: shipwright_manifest::ExecutableKind::Lsp,
        language: shipwright_manifest::Language::Rust,
        product: Some("sharplsp"),
        capabilities: &[],
        build: shipwright::BuildInfo {
            git_sha: option_env!("GIT_SHA"),
            git_dirty: None,
            build_time: option_env!("BUILD_TIME"),
            target: Some(env!("TARGET")),
            toolchain: None,
        },
    };
    let args: Vec<String> = std::env::args().collect();
    match shipwright::dispatch(&args, &mut std::io::stdout(), &spec) {
        Ok(true) => return ExitCode::SUCCESS,
        Ok(false) => {}
        Err(e) => {
            eprintln!("version dispatch error: {e}");
            return ExitCode::FAILURE;
        }
    }

    let log_dir = std::env::temp_dir().join("sharplsp-logs");
    let file_appender = tracing_appender::rolling::daily(&log_dir, "sharplsp.log");
    let (file_writer, _guard) = tracing_appender::non_blocking(file_appender);

    let directive = utils::log_filter_directive(std::env::var("RUST_LOG").ok().as_deref());
    let env_filter = tracing_subscriber::EnvFilter::try_new(&directive)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(utils::DEFAULT_LOG_FILTER));

    // Only emit ANSI colors when stderr is an interactive terminal. Editors
    // (e.g. VS Code) capture stderr into a plain Output panel where escape
    // codes would render as garbage. See issue #78 / [DIST-CLEAN-OUTPUT].
    let stderr_is_terminal = std::io::stderr().is_terminal();
    // Kept until `main` returns: dropping it flushes the last spans and metrics.
    let telemetry = telemetry::Telemetry::start();
    let exported = telemetry
        .as_ref()
        .map(|telemetry| tracing_opentelemetry::layer().with_tracer(telemetry.tracer()));
    tracing_subscriber::registry()
        .with(env_filter)
        .with(exported)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(stderr_is_terminal),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(file_writer)
                .json(),
        )
        .init();

    info!(log_path = %log_dir.display(), "SharpLsp LSP starting");

    match run_server() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("SharpLsp LSP exited with error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Initialize the LSP connection, start sidecars, and run the main message loop.
/// Initialize the LSP connection, start sidecars, and run the main message loop.
fn run_server() -> Result<()> {
    let (connection, io_threads) = Connection::stdio();
    let init_params = initialize_connection(&connection)?;
    let workspace_root = resolve_workspace_root(&init_params);
    let options = init_params.initialization_options.as_ref();
    let session = load_configuration(workspace_root.as_deref(), options)?;
    let config = &session.config;

    info!(
        "SharpLsp LSP initialized (log_level={}, debounce_ms={})",
        config.server.log_level, config.server.debounce_ms
    );
    semantic::requests::configure(config.server.debounce_ms);
    workspace_open::configure_scripts(&config.fsharp.script_arguments);

    // Create tokio runtime for async sidecar IPC.
    let runtime = tokio::runtime::Runtime::new().context("create tokio runtime")?;

    // Shared VFS — created here so the solution-diagnostics verification pass
    // can consult it before re-syncing files from disk and clobbering live edits.
    let vfs = Arc::new(Vfs::new());

    let sidecar_root = workspace_root.as_deref().unwrap_or(&session.fallback_root);
    let csharp_sidecar =
        enabled_sidecar(config.csharp.enabled, sidecar_root, SidecarManager::csharp);
    let fsharp_sidecar =
        enabled_sidecar(config.fsharp.enabled, sidecar_root, SidecarManager::fsharp);
    let host = HostHandles {
        runtime: &runtime,
        vfs: &vfs,
        sender: &connection.sender,
        csharp: csharp_sidecar.as_ref(),
        fsharp: fsharp_sidecar.as_ref(),
    };

    start_diagnostic_pumps(&host, &init_params.capabilities, config)?;
    let csharp_event_pump = start_csharp_event_pump(host.csharp, host.runtime, host.sender.clone());

    let solution = open_workspaces(&host, workspace_root.as_deref(), options, config)?;
    let mut services = start_host_services(session, solution, &connection, &host);
    watch_workspace_folders(&init_params, &mut services, &host);

    main_loop(
        &connection,
        &runtime,
        &mut services,
        csharp_sidecar.as_ref(),
        fsharp_sidecar.as_ref(),
        &vfs,
    )?;

    shutdown_host(
        runtime,
        services,
        csharp_event_pump,
        csharp_sidecar.as_ref(),
        fsharp_sidecar.as_ref(),
        connection,
        io_threads,
    )
}

/// Answer `initialize` by hand: capabilities depend on what the client itself
/// supports, so `Connection::initialize` is not used.
fn initialize_connection(connection: &Connection) -> Result<InitializeParams> {
    let (initialize_id, raw_params) = connection.initialize_start()?;
    let init_params: InitializeParams = lspkit_server::capabilities::decode_initialize(raw_params)
        .context("deserialize InitializeParams")?;
    let server_capabilities = capabilities::build(&init_params.capabilities);
    target_framework::remember_client(&init_params.capabilities);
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
fn resolve_workspace_root(init_params: &InitializeParams) -> Option<PathBuf> {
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
struct SessionConfig {
    /// The root configuration was discovered from: the first workspace folder,
    /// else the process's current directory (single-file mode); `None` when
    /// neither exists.
    root: Option<PathBuf>,
    /// Stands in for a root when none is known (single-file mode): used solely
    /// for IPC and profiler paths — the actual workspace path is sent via
    /// workspace/open once the first file opens.
    fallback_root: PathBuf,
    /// The configuration service answering later configuration changes.
    configuration: configuration::Configuration,
    /// The configuration applied at start-up.
    config: config::SharpLspConfig,
}

/// Load the session's configuration. Single-file mode still honours a
/// `sharplsp.toml`: discovery falls back to the process's current directory,
/// which is the directory the editor launched the server in. Opening one file
/// inside a configured tree must not silently ignore that tree's configuration
/// just because no workspace folder was sent ([SCRIPT-DETECT]). The editor's
/// settings arrive as `initializationOptions` before any workspace opens, so
/// a solution chosen there loads first time.
/// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
fn load_configuration(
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
struct HostHandles<'a> {
    /// The async runtime the sidecar IPC and pumps run on.
    runtime: &'a tokio::runtime::Runtime,
    /// The shared VFS the diagnostics passes consult.
    vfs: &'a Arc<Vfs>,
    /// The client's outgoing message channel.
    sender: &'a crossbeam_channel::Sender<Message>,
    /// The C# sidecar manager, when C# is enabled.
    csharp: Option<&'a Arc<SidecarManager>>,
    /// The F# sidecar manager, when F# is enabled.
    fsharp: Option<&'a Arc<SidecarManager>>,
}

/// Start `start`'s sidecar under `root` when its language is enabled.
fn enabled_sidecar(
    enabled: bool,
    root: &Path,
    start: impl FnOnce(&Path) -> SidecarManager,
) -> Option<Arc<SidecarManager>> {
    enabled.then(|| Arc::new(start(root)))
}

/// Start pull-diagnostics state, the vulnerability advisory feed and the
/// sidecar event pumps.
fn start_diagnostic_pumps(
    host: &HostHandles<'_>,
    capabilities: &ClientCapabilities,
    config: &config::SharpLspConfig,
) -> Result<()> {
    pull_diagnostics::state::initialize(
        capabilities,
        &config.diagnostics,
        host.runtime,
        [host.csharp, host.fsharp],
        host.sender.clone(),
    )?;
    nuget::vulnerability::configure(&config.nuget.vulnerabilities);
    nuget::vulnerability::attach_documents(host.vfs);
    pull_diagnostics::events::start(
        [host.fsharp, host.csharp],
        host.runtime,
        host.sender,
        host.vfs,
    );
    Ok(())
}

/// Eagerly open workspaces in sidecars when a workspace root is available.
/// Health monitoring must wait until workspace/open completes — otherwise the
/// health check can time out on the transport lock (held by workspace/open),
/// declare a false crash, and kill the sidecar before the solution is loaded.
/// When no workspace root exists (single-file mode), workspace/open is
/// deferred until the first `didOpen` notification.
/// The C# sidecar opens the configured solution when `csharp.solution_path`
/// names one; a root holding several solutions is otherwise ambiguous, loads
/// nothing, and is shown as an error unless the client picks the solution
/// itself. Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
fn open_workspaces(
    host: &HostHandles<'_>,
    workspace_root: Option<&Path>,
    options: Option<&serde_json::Value>,
    config: &config::SharpLspConfig,
) -> Result<workspace_open::SolutionChoice> {
    let solution = workspace_open::SolutionChoice::new(
        workspace_root,
        config,
        host.sender,
        !workspace_open::client_picks_solution(options),
    );
    let [csharp_target, fsharp_target] = solution.eager_targets();
    if let Some(target) = solution.diagnostics_target() {
        pull_diagnostics::state::select_workspace(&target.to_string_lossy())?;
    }
    start_eager_opens(
        host,
        config,
        [csharp_target, fsharp_target],
        solution.report(),
    );
    Ok(solution)
}

/// Tell both sidecars to open their eager targets; only the C# open reports
/// solution failures back to the client.
fn start_eager_opens(
    host: &HostHandles<'_>,
    config: &config::SharpLspConfig,
    [csharp_target, fsharp_target]: [Option<&PathBuf>; 2],
    report: Option<&crossbeam_channel::Sender<Message>>,
) {
    workspace_open::start_sidecar(
        host.csharp,
        csharp_target,
        OpenFollowUp::new(config, host.vfs, Some(host.sender), report),
        host.runtime,
    );
    workspace_open::start_sidecar(
        host.fsharp,
        fsharp_target,
        OpenFollowUp::new(config, host.vfs, Some(host.sender), None),
        host.runtime,
    );
}

/// Mount the host services: the profiler under the configuration root, else
/// the fallback root in single-file mode.
fn start_host_services(
    session: SessionConfig,
    solution: workspace_open::SolutionChoice,
    connection: &Connection,
    host: &HostHandles<'_>,
) -> HostServices {
    let profiler_root = session.root.as_deref().unwrap_or(&session.fallback_root);
    host_services(
        profiler_root,
        session.configuration,
        solution,
        &session.config,
        connection,
        host.runtime,
    )
}

/// Discover build targets for every workspace folder so reactive test
/// discovery has something to watch from the first request.
fn watch_workspace_folders(
    init_params: &InitializeParams,
    services: &mut HostServices,
    host: &HostHandles<'_>,
) {
    let Some(folders) = &init_params.workspace_folders else {
        return;
    };
    let targets: Vec<_> = folders
        .iter()
        .filter_map(|folder| paths::uri_to_path(folder.uri.as_str()).ok())
        .collect();
    services.builds.replace(&targets, host.runtime, host.sender);
}

/// Stop everything in order: the host services and sidecars, the diagnostics
/// state, the runtime, then the connection — so the writer thread's channel
/// closes and `io_threads.join()` completes.
fn shutdown_host(
    runtime: tokio::runtime::Runtime,
    services: HostServices,
    csharp_event_pump: Option<tokio::task::JoinHandle<()>>,
    csharp: Option<&Arc<SidecarManager>>,
    fsharp: Option<&Arc<SidecarManager>>,
    connection: Connection,
    io_threads: lsp_server::IoThreads,
) -> Result<()> {
    shutdown_services(&runtime, services, csharp_event_pump, csharp, fsharp);
    pull_diagnostics::state::shutdown()?;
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
fn shutdown_services(
    runtime: &tokio::runtime::Runtime,
    services: HostServices,
    csharp_event_pump: Option<tokio::task::JoinHandle<()>>,
    csharp: Option<&Arc<SidecarManager>>,
    fsharp: Option<&Arc<SidecarManager>>,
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
async fn shutdown_sidecars(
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
fn start_csharp_event_pump(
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
async fn handle_csharp_event(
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

// ── Main Loop ─────────────────────────────────────────────────────

/// The per-connection services the main loop routes to: live configuration
/// and the mounted profiler ([PROFILER-SHARED-LIBRARY-HOST]).
struct HostServices {
    /// Native build-output observations for reactive test discovery.
    builds: build_monitor::BuildMonitor,
    /// Configuration requests and change notifications.
    configuration: configuration::Configuration,
    /// Profiler commands, notifications and cancellation.
    profiler: profiler::host::ProfilerHost,
    /// The solution the C# sidecar opens, reopened when settings move it.
    solution: workspace_open::SolutionChoice,
    /// The configuration last applied, which a change is measured against
    /// ([CONFIG-RESOLUTION-LIVE]).
    applied: config::SharpLspConfig,
}

/// Mount the profiler under `profiler_root` beside the configuration service.
fn host_services(
    profiler_root: &std::path::Path,
    configuration: configuration::Configuration,
    solution: workspace_open::SolutionChoice,
    config: &config::SharpLspConfig,
    connection: &Connection,
    runtime: &tokio::runtime::Runtime,
) -> HostServices {
    let profiler = profiler::host::ProfilerHost::mount(
        profiler_root,
        &config.profiler,
        connection.sender.clone(),
        runtime,
    );
    let mut builds = build_monitor::BuildMonitor::default();
    builds.replace(
        &[profiler_root.to_string_lossy().into_owned()],
        runtime,
        &connection.sender,
    );
    HostServices {
        builds,
        configuration,
        profiler,
        solution,
        applied: config.clone(),
    }
}

/// Process LSP messages until the connection closes or exit is received.
fn main_loop(
    connection: &Connection,
    runtime: &tokio::runtime::Runtime,
    services: &mut HostServices,
    csharp_sidecar: Option<&Arc<SidecarManager>>,
    fsharp_sidecar: Option<&Arc<SidecarManager>>,
    vfs: &Arc<Vfs>,
) -> Result<()> {
    let parsers = TsParsers::new();
    let mut trees = Trees::new();
    let mut shutdown_requested = false;
    let diagnostic_requests =
        diagnostic_requests(runtime, [fsharp_sidecar, csharp_sidecar], vfs, connection);
    let (inbound, internal) =
        inbound_with_inputs(connection, diagnostic_requests.cancellation_handle())?;
    let _config_watch = configuration_live::ConfigWatch::start(
        services.configuration.root(),
        runtime.handle(),
        &internal,
    );

    for msg in &inbound {
        match msg {
            Message::Request(req) => {
                if shutdown_requested {
                    let resp = Response::new_err(
                        req.id,
                        error_code_i32(lsp_server::ErrorCode::InvalidRequest),
                        "server is shutting down".to_string(),
                    );
                    connection.sender.send(Message::Response(resp))?;
                    continue;
                }

                if req.method == "sharplsp/configuration" {
                    services.configuration.respond(req, connection)?;
                    continue;
                }
                if services
                    .profiler
                    .dispatch(&req, runtime, &connection.sender)
                {
                    continue;
                }
                let settled = dispatch::settled_without_compiler(&req, &trees);
                if diagnostic_requests.dispatch(&req, runtime, settled)? {
                    continue;
                }
                let (method, started) = (req.method.clone(), std::time::Instant::now());
                let answered = telemetry::request_span(&method).in_scope(|| {
                    dispatch::handle_request(
                        req,
                        vfs,
                        &parsers,
                        &trees,
                        connection,
                        runtime,
                        csharp_sidecar,
                        fsharp_sidecar,
                    )
                });
                telemetry::record_request(&method, started.elapsed(), answered.is_ok());
                answered?;
            }
            Message::Notification(notif) => {
                let Some(notif) = service_notifications::route(
                    notif,
                    services,
                    &diagnostic_requests,
                    [csharp_sidecar, fsharp_sidecar],
                    vfs,
                    runtime,
                    &connection.sender,
                ) else {
                    continue;
                };
                if notif.method == SHUTDOWN_ANSWERED {
                    diagnostic_requests.cancel_all();
                    shutdown_requested = true;
                    continue;
                }
                if notif.method == "exit" {
                    info!("Exit notification received");
                    return Ok(());
                }
                if notif.method == DidOpenTextDocument::METHOD {
                    notifications::init_workspace_for_file(
                        &notif,
                        runtime,
                        [csharp_sidecar, fsharp_sidecar],
                        OpenFollowUp::new(&services.applied, vfs, Some(&connection.sender), None),
                    );
                }
                notifications::handle(
                    notif,
                    &mut notifications::DocumentContext {
                        vfs,
                        parsers: &parsers,
                        trees: &mut trees,
                        connection,
                        runtime,
                        sidecars: [csharp_sidecar, fsharp_sidecar],
                    },
                );
            }
            Message::Response(_) => {
                // We don't send requests to the client yet.
            }
        }
    }

    Ok(())
}
