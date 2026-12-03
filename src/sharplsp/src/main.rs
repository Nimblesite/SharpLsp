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
mod startup;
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
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use lsp_server::{Connection, Message, Response};
use lsp_types::notification::{DidOpenTextDocument, Notification as _};
use tracing::{error, info};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::inbound::{SHUTDOWN_ANSWERED, diagnostic_requests, inbound_with_inputs};
use crate::sidecar::manager::SidecarManager;
use crate::startup::{
    HostHandles, enabled_sidecar, initialize_connection, load_configuration, open_workspaces,
    resolve_workspace_root, shutdown_host, start_csharp_event_pump, start_diagnostic_pumps,
    start_host_services, watch_workspace_folders,
};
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
