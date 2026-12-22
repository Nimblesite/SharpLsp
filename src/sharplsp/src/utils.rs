//! Shared utility functions used across multiple modules.

use anyhow::Result;
use lsp_types::{Position, Range, TextEdit, Uri};
use tracing::warn;

use crate::sidecar::manager::SidecarManager;

/// Request identifying a position in a file, sent to a sidecar. Serialized as a
/// positional `MessagePack` array `(file_path, line, character)` matching the
/// sidecars' `PositionRequest` Key layout.
#[derive(serde::Serialize)]
pub struct SidecarPositionReq {
    /// Absolute path to the source file.
    pub file_path: String,
    /// Zero-based line number.
    pub line: u32,
    /// Zero-based character offset within the line.
    pub character: u32,
}

impl SidecarPositionReq {
    /// The request for `position` in the document at `uri`.
    pub fn at(uri: &Uri, position: Position) -> Result<Self> {
        Ok(Self {
            file_path: crate::paths::uri_to_path(uri.as_str())?,
            line: position.line,
            character: position.character,
        })
    }
}

/// Request identifying a range in a file, sent to a sidecar. Serialized as a
/// positional `MessagePack` array `(file_path, start_line, start_character,
/// end_line, end_character)` matching the sidecars' range request Key layouts.
#[derive(serde::Serialize)]
pub struct SidecarRangeReq {
    /// Absolute path to the source file.
    pub file_path: String,
    /// Zero-based start line.
    pub start_line: u32,
    /// Zero-based start character.
    pub start_character: u32,
    /// Zero-based end line.
    pub end_line: u32,
    /// Zero-based end character.
    pub end_character: u32,
}

impl SidecarRangeReq {
    /// The request for `range` in the document at `uri`.
    pub fn at(uri: &Uri, range: Range) -> Result<Self> {
        Ok(Self {
            file_path: crate::paths::uri_to_path(uri.as_str())?,
            start_line: range.start.line,
            start_character: range.start.character,
            end_line: range.end.line,
            end_character: range.end.character,
        })
    }
}

/// Run `handle` over `req`'s params when a sidecar is attached, and answer
/// `null` when none is: a request the sidecar would serve has nothing to say
/// without it. The params are only read once a sidecar is known to exist.
pub fn with_sidecar<P: serde::de::DeserializeOwned>(
    req: lsp_server::Request,
    sidecar: Option<&std::sync::Arc<SidecarManager>>,
    handle: impl FnOnce(&SidecarManager, P) -> Result<serde_json::Value>,
) -> Result<serde_json::Value> {
    let Some(sidecar) = sidecar else {
        tracing::debug!(method = %req.method, "no sidecar available; answering null");
        return Ok(serde_json::Value::Null);
    };
    handle(sidecar, serde_json::from_value(req.params)?)
}

/// Who is asking a sidecar: the runtime that drives the exchange and, for a
/// request that can be cancelled or superseded, its lifetime.
/// [DIAG-ANALYSIS-CANCELLATION]
#[derive(Clone, Copy)]
pub struct Caller<'a> {
    /// Drives the sidecar exchange.
    pub runtime: &'a tokio::runtime::Handle,
    /// Ends the exchange when the request is cancelled or superseded.
    pub cancel: Option<&'a lspkit_server::CancellationToken>,
}

impl<'a> From<&'a tokio::runtime::Runtime> for Caller<'a> {
    fn from(runtime: &'a tokio::runtime::Runtime) -> Self {
        runtime.handle().into()
    }
}

impl<'a> From<&'a tokio::runtime::Handle> for Caller<'a> {
    fn from(runtime: &'a tokio::runtime::Handle) -> Self {
        Self {
            runtime,
            cancel: None,
        }
    }
}

/// Send `request` to the sidecar as `method` and decode its answer.
///
/// `Ok(None)` when the sidecar call itself fails: the handler then answers with
/// its method's empty value, because a sidecar that is still loading — or has
/// crashed — must degrade the feature, never fail the LSP request.
pub fn request_sidecar<'a, T: serde::de::DeserializeOwned, R: serde::Serialize>(
    caller: impl Into<Caller<'a>>,
    sidecar: &SidecarManager,
    method: &str,
    request: &R,
) -> Result<Option<T>> {
    let caller = caller.into();
    let payload = rmp_serde::to_vec(request)?;
    let exchange = sidecar.request_cancellable(method, payload, caller.cancel);
    match caller.runtime.block_on(exchange) {
        Ok(bytes) => Ok(Some(rmp_serde::from_slice(&bytes)?)),
        Err(err) => {
            warn!(method, error = %format_args!("{err:#}"), "sidecar request unavailable");
            Ok(None)
        }
    }
}

/// Send `request` to the sidecar as `method` and decode its answer, answering
/// `Err` — carrying the sidecar's own refusal reason — when anything fails.
/// For requests whose failure must reach the user instead of degrading to an
/// empty answer. [REFACTOR-NEVER-SILENT]
pub fn request_sidecar_strict<T: serde::de::DeserializeOwned, R: serde::Serialize>(
    runtime: &tokio::runtime::Runtime,
    sidecar: &SidecarManager,
    method: &str,
    request: &R,
) -> Result<T> {
    runtime.block_on(ask_sidecar_strict(sidecar, method, request))
}

/// [`request_sidecar_strict`] for work already running on the runtime.
/// [REFACTOR-NEVER-SILENT]
pub async fn ask_sidecar_strict<T: serde::de::DeserializeOwned, R: serde::Serialize>(
    sidecar: &SidecarManager,
    method: &str,
    request: &R,
) -> Result<T> {
    let payload = rmp_serde::to_vec(request)?;
    let answer = sidecar
        .request(method, payload)
        .await
        .map_err(|error| anyhow::anyhow!(sidecar_reason(&error)))?;
    Ok(rmp_serde::from_slice(&answer)?)
}

/// The sidecar's refusal in plain words: its own reason, without the transport
/// prefix the IPC layer writes in front of it. Recognized by its documented
/// prefix, like `pull_diagnostics` does. [REFACTOR-NEVER-SILENT]
fn sidecar_reason(error: &anyhow::Error) -> String {
    const REFUSAL_PREFIX: &str = "sidecar error: ";
    let full = format!("{error:#}");
    full.strip_prefix(REFUSAL_PREFIX)
        .map(str::to_string)
        .unwrap_or(full)
}

/// Request identifying a whole file, sent to a sidecar. Serialized as a
/// positional `MessagePack` array `(file_path)` matching the sidecars'
/// `FileRequest` Key layout.
#[derive(serde::Serialize)]
pub struct SidecarFileReq {
    /// Absolute path to the source file.
    pub file_path: String,
}

/// A text edit returned by the sidecar in flat-coordinate form. Shared by the
/// formatting, code-action, and completion-resolve flows, which deserialize it
/// and map it into an LSP [`TextEdit`].
#[derive(serde::Deserialize)]
pub struct SidecarTextEdit {
    /// Start line of the range to replace.
    pub start_line: u32,
    /// Start character offset within the start line.
    pub start_character: u32,
    /// End line of the range to replace.
    pub end_line: u32,
    /// End character offset within the end line.
    pub end_character: u32,
    /// Replacement text to insert at the range.
    pub new_text: String,
}

/// Convert a sidecar text edit into an LSP [`TextEdit`].
pub fn map_text_edit(edit: &SidecarTextEdit) -> TextEdit {
    TextEdit {
        range: Range::new(
            Position::new(edit.start_line, edit.start_character),
            Position::new(edit.end_line, edit.end_character),
        ),
        new_text: edit.new_text.clone(),
    }
}

/// Convert a slice of sidecar text edits into LSP [`TextEdit`]s.
pub fn map_text_edits(edits: &[SidecarTextEdit]) -> Vec<TextEdit> {
    edits.iter().map(map_text_edit).collect()
}

/// Windows `CREATE_NO_WINDOW` process-creation flag. Without it, every child
/// process (sidecars, dotnet invocations, profiler tools) flashes a console
/// window when the host itself runs without one (i.e. launched by an editor).
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Make `command` a background process of the host: it opens no console window, and reads
/// nothing. The host's own input is the editor's connection, whose messages a child would
/// take, or wait on forever. Implements [SIDECAR-STARTUP-SPAWN].
pub fn run_in_background(command: &mut tokio::process::Command) {
    let _ = command.stdin(std::process::Stdio::null());
    #[cfg(windows)]
    let _ = command.creation_flags(CREATE_NO_WINDOW);
}

/// Warnings, errors, and lifecycle events only (#564). [SIDECAR-OBSERVABILITY]
pub const QUIET_LOG_FILTER: &str = "warn,sharplsp::sidecar::manager=info,sharplsp::workspace_open=info,salsa=error,lsp_profiler::process=error";

/// The level when `RUST_LOG` is unset, `normal`, or bare `info`: lifecycle and
/// problems, never per-request IPC, Salsa's revision and query lines (#564) or
/// the profiler's process-list polling (#666). [SIDECAR-OBSERVABILITY]
pub const DEFAULT_LOG_FILTER: &str = "info,salsa=warn,lsp_profiler::process=warn";

/// Per-request IPC and sidecar router logging without Salsa query spam (#564).
/// [SIDECAR-OBSERVABILITY]
pub const VERBOSE_LOG_FILTER: &str = "debug,salsa=warn,lsp_profiler::process=warn";

/// Full trace including Salsa and router internals (#564). [SIDECAR-OBSERVABILITY]
pub const TRACE_LOG_FILTER: &str = "trace";

/// True when `spec` is unset, empty, `info`, or `normal` (the default mode).
/// [SIDECAR-OBSERVABILITY]
pub fn is_default_log_spec(spec: Option<&str>) -> bool {
    match spec.map(str::trim) {
        None | Some("") => true,
        Some(raw) => raw.eq_ignore_ascii_case("info") || raw.eq_ignore_ascii_case("normal"),
    }
}

/// Resolve the tracing filter from `RUST_LOG` or `[server] log_level`.
///
/// Named modes `quiet`, `normal` (default, alias `info`), `verbose`, and `trace`
/// expand to curated filters that keep Salsa and profiler polling quiet unless
/// explicitly requested (#564). Custom tracing directives pass through unchanged.
/// [SIDECAR-OBSERVABILITY]
pub fn log_filter_directive(rust_log: Option<&str>) -> String {
    match rust_log.map(str::trim).filter(|raw| !raw.is_empty()) {
        None => DEFAULT_LOG_FILTER.to_owned(),
        Some(raw) if raw.eq_ignore_ascii_case("info") || raw.eq_ignore_ascii_case("normal") => {
            DEFAULT_LOG_FILTER.to_owned()
        }
        Some(raw) if raw.eq_ignore_ascii_case("quiet") => QUIET_LOG_FILTER.to_owned(),
        Some(raw) if raw.eq_ignore_ascii_case("verbose") => VERBOSE_LOG_FILTER.to_owned(),
        Some(raw) if raw.eq_ignore_ascii_case("trace") => TRACE_LOG_FILTER.to_owned(),
        Some(raw) => raw.to_owned(),
    }
}

/// Map a host logging mode or `RUST_LOG` directive to the Serilog minimum level
/// name that both C# and F# sidecars consume (#564). A named mode has its own
/// level (`src/proofs/LoggingModes.lean`); any other directive gives sidecars the
/// host filter's most verbose enabled level, wherever it is named.
/// [SIDECAR-OBSERVABILITY]
pub fn sidecar_log_level_for(spec: &str) -> &'static str {
    match spec.trim().to_ascii_lowercase().as_str() {
        "" | "normal" | "info" => "Information",
        "quiet" | "warning" => "Warning",
        "verbose" => "Debug",
        "trace" => "Verbose",
        "fatal" => "Fatal",
        directive => tracing_subscriber::EnvFilter::try_new(directive)
            .ok()
            .and_then(|filter| filter.max_level_hint())
            .map_or("Information", serilog_level),
    }
}

/// The Serilog name of a tracing level filter. [SIDECAR-OBSERVABILITY]
fn serilog_level(max: tracing::level_filters::LevelFilter) -> &'static str {
    match max.into_level() {
        Some(tracing::Level::TRACE) => "Verbose",
        Some(tracing::Level::DEBUG) => "Debug",
        Some(tracing::Level::INFO) => "Information",
        Some(tracing::Level::WARN) => "Warning",
        Some(tracing::Level::ERROR) => "Error",
        None => "Fatal",
    }
}

/// Safely convert `usize` to `u32`, clamping to `u32::MAX` on overflow.
pub fn usize_to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_text_edit_translates_range_and_text() {
        let edit = SidecarTextEdit {
            start_line: 1,
            start_character: 2,
            end_line: 3,
            end_character: 4,
            new_text: "x".to_string(),
        };
        let mapped = map_text_edit(&edit);
        assert_eq!(mapped.range.start, Position::new(1, 2));
        assert_eq!(mapped.range.end, Position::new(3, 4));
        assert_eq!(mapped.new_text, "x");
    }

    /// The sidecar's own refusal reaches the caller bare, without the IPC
    /// transport prefix; every other failure keeps its full chain.
    /// [REFACTOR-NEVER-SILENT]
    #[test]
    fn sidecar_reason_strips_only_the_transport_prefix() {
        let refusal: anyhow::Error =
            anyhow::anyhow!("sidecar error: the code action is no longer available");
        assert_eq!(
            sidecar_reason(&refusal),
            "the code action is no longer available",
            "a refusal arrives as its own plain-words reason"
        );

        let transport: anyhow::Error = anyhow::anyhow!("sidecar transport closed");
        assert_eq!(
            sidecar_reason(&transport),
            "sidecar transport closed",
            "a transport failure keeps its full description"
        );
    }

    /// Bare `RUST_LOG=info` (what VS Code passes by default) must still quiet
    /// Salsa's revision and query lines, while explicit `debug` or `salsa=...`
    /// overrides pass through unchanged (#564). [SIDECAR-OBSERVABILITY]
    #[test]
    fn log_filter_directive_quiets_salsa_for_default_and_bare_info() {
        assert_eq!(
            log_filter_directive(None),
            "info,salsa=warn,lsp_profiler::process=warn"
        );
        assert_eq!(
            log_filter_directive(Some("")),
            "info,salsa=warn,lsp_profiler::process=warn"
        );
        assert_eq!(
            log_filter_directive(Some("info")),
            "info,salsa=warn,lsp_profiler::process=warn"
        );
        assert_eq!(
            log_filter_directive(Some(" INFO ")),
            "info,salsa=warn,lsp_profiler::process=warn"
        );
        assert_eq!(log_filter_directive(Some("debug")), "debug");
        assert_eq!(
            log_filter_directive(Some("info,salsa=debug")),
            "info,salsa=debug"
        );
        assert_eq!(log_filter_directive(Some("normal")), DEFAULT_LOG_FILTER);
        assert_eq!(log_filter_directive(Some("quiet")), QUIET_LOG_FILTER);
        assert_eq!(log_filter_directive(Some("verbose")), VERBOSE_LOG_FILTER);
        assert_eq!(log_filter_directive(Some("trace")), TRACE_LOG_FILTER);
        assert!(is_default_log_spec(None));
        assert!(is_default_log_spec(Some("info")));
        assert!(is_default_log_spec(Some("normal")));
        assert!(!is_default_log_spec(Some("verbose")));
    }

    #[test]
    fn sidecar_log_level_maps_every_mode_to_serilog_level() {
        assert_eq!(sidecar_log_level_for("quiet"), "Warning");
        assert_eq!(sidecar_log_level_for("warn"), "Warning");
        assert_eq!(sidecar_log_level_for("normal"), "Information");
        assert_eq!(sidecar_log_level_for("info"), "Information");
        assert_eq!(sidecar_log_level_for(""), "Information");
        assert_eq!(sidecar_log_level_for("verbose"), "Debug");
        assert_eq!(sidecar_log_level_for("debug"), "Debug");
        assert_eq!(sidecar_log_level_for("trace"), "Verbose");
        assert_eq!(sidecar_log_level_for("error"), "Error");
        assert_eq!(sidecar_log_level_for("off"), "Fatal");
        assert_eq!(sidecar_log_level_for("debug,salsa=warn"), "Debug");
    }

    /// A custom `RUST_LOG` directive gives sidecars the host's most verbose
    /// enabled level, wherever in the directive it is named.
    #[test]
    fn custom_directive_gives_sidecars_the_most_verbose_host_level() {
        assert_eq!(sidecar_log_level_for("sharplsp=debug"), "Debug");
        assert_eq!(sidecar_log_level_for("warn,sharplsp=trace"), "Verbose");
        assert_eq!(
            sidecar_log_level_for("error,sharplsp::sidecar=info"),
            "Information"
        );
        assert_eq!(sidecar_log_level_for("WARN"), "Warning");
        assert_eq!(
            sidecar_log_level_for("not a [valid directive"),
            "Information"
        );
    }
}
