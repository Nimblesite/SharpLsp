//! End-to-end test harness, shared fixtures, and helper functions.
//!
//! All sub-modules `use super::*;` to access everything defined here.

#![expect(
    clippy::unwrap_used,
    reason = "test code — panics are the correct failure mode"
)]
#![expect(
    clippy::expect_used,
    reason = "test code — panics are the correct failure mode"
)]
#![expect(
    clippy::indexing_slicing,
    reason = "test code — JSON indexing panics are acceptable test failures"
)]
#![expect(
    clippy::panic,
    reason = "test code — panics are the correct failure mode"
)]
#![expect(
    clippy::too_many_lines,
    reason = "repo test policy (AGENTS.md Testing): long use-case tests, 2-3 user interactions with 3+ assertions each"
)]

/// `object` with `value` moved in as its `key` member, so a JSON argument is
/// handed on rather than copied.
pub fn with_member(mut object: Value, key: &str, value: Value) -> Value {
    object[key] = value;
    object
}

// ── Infrastructure sub-modules ────────────────────────────────────
#[path = "../support/built_binary.rs"]
mod built_binary;
pub use built_binary::built_sharplsp;
mod client_spawn;
pub mod fixtures;
pub mod fixtures_cross_language;
pub mod fixtures_fixall;
pub mod fixtures_medium;
pub mod fixtures_monorepo;
pub mod fixtures_razor;
pub mod nav_helpers;
pub mod session_helpers;

// ── Test sub-modules ──────────────────────────────────────────────
pub mod build_monitor;
pub mod call_hierarchy_tests;
pub mod code_action_never_silent;
pub mod code_action_watched_reload;
pub mod code_actions_tests;
pub mod compiler_cancellation;
pub mod completion_acceptance;
pub mod configuration_live;
pub mod configuration_session;
pub mod coverage_boost;
pub mod coverage_boost2;
pub mod coverage_boost3;
pub mod dead_code_cross_language;
pub mod dead_code_extensions;
pub mod definition;
pub mod definition_cross_language;
pub mod definition_full_stack;
pub mod definition_no_sidecar;
pub mod diagnostic_tags;
pub mod diagnostics;
pub mod diagnostics_full_stack;
pub mod document_sync;
pub mod editor_navigation;
pub mod explorer_lazy;
pub mod file_based_closure;
pub mod filebased_diagnostics;
pub mod filebased_folder;
pub mod fixall_command_tests;
pub mod fixall_enforce_files_tests;
pub mod fixall_enforce_tests;
pub mod fixall_fsharp_tests;
pub mod fixall_tests;
pub mod folding;
pub mod formatting_contract;
pub mod fsharp;
pub mod fsharp_file_order;
pub mod fsharp_import_fix;
pub mod fsharp_script_arguments;
pub mod fsharp_script_packages;
pub mod full_stack;
pub mod full_stack_features;
pub mod full_stack_hierarchy;
pub mod full_stack_semantic;
pub mod hot_reload;
pub mod hover;
pub mod idle_logging;
pub mod inlay_hints_tests;
pub mod language_gated_start;
pub mod lazy_routing;
pub mod lifecycle;
pub mod logging;
pub mod lsp_features;
pub mod monorepo_load;
pub mod multi_solution;
pub mod native_reload_contention;
pub mod navigation_kinds;
pub mod navigation_latency;
pub mod navigation_session;
pub mod nuget_project_contract;
pub mod nuget_restore;
pub mod nuget_unused_full_stack;
pub mod performance_budgets;
pub mod profiler_shared;
pub mod progressive_load;
pub mod pull_diagnostics;
pub mod razor;
pub mod razor_collocation;
pub mod razor_fsharp;
pub mod razor_hierarchy;
pub mod razor_mvc;
pub mod razor_selection;
pub mod razor_workspace_pull_session;
pub mod references;
pub mod region_session;
pub mod selected_solution_open;
pub mod selection;
pub mod semantic_coverage;
pub mod semantic_memo_session;
pub mod semantic_tokens_tests;
pub mod sidecar_orphan;
pub mod sidecar_shutdown;
pub mod solution_switch_memory;
pub mod sort_members;
pub mod sort_members_extra;
pub mod standalone_csproj;
pub mod startup_session;
pub mod statement_stop;
pub mod symbols;
pub mod target_framework;
pub mod telemetry_export;
pub mod tokens_session;
pub mod type_hierarchy_tests;
pub mod user_session_csharp;
pub mod user_session_fsharp;
pub mod version;
pub mod watched_reload_selection;
pub mod workspace_diagnostic_interruption;
pub mod workspace_diagnostic_protocol;
pub mod workspace_diagnostic_session;
mod workspace_diagnostic_support;
pub mod workspace_footprint;
pub mod workspace_symbol_search;
pub mod workspace_symbols;
pub mod workspace_symbols_linked;
pub mod workspace_symbols_selection;

// ── Re-exports so `use super::*;` in test modules gets everything ─
pub use fixtures::*;
pub use fixtures_cross_language::*;
pub use fixtures_fixall::*;
pub use fixtures_medium::*;
pub use fixtures_monorepo::*;
pub use fixtures_razor::*;
pub use nav_helpers::*;
pub use session_helpers::*;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wait_timeout::ChildExt;

// ── Test Harness ──────────────────────────────────────────────────

/// Atomic counter for generating unique request IDs across tests.
pub static REQUEST_ID: AtomicI32 = AtomicI32::new(1);

pub fn next_id() -> i32 {
    REQUEST_ID.fetch_add(1, Ordering::Relaxed)
}

/// A running LSP server process with helpers for the JSON-RPC protocol.
pub struct LspClient {
    pub child: Child,
    pub stdin: Option<ChildStdin>,
    pub reader: BufReader<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    /// Holds the generated config directory for [`LspClient::start_without_sidecars`]
    /// so it outlives the server process running inside it. Never read: dropping it
    /// deletes the directory, so ownership is the whole point.
    config_dir: Option<tempfile::TempDir>,
}

impl LspClient {
    /// Spawn the sharplsp binary (stderr suppressed for fast tests).
    pub fn start() -> Self {
        Self::spawn(Stdio::null())
    }

    /// Spawn with stderr visible (for full-stack tests that need sidecar logs).
    pub fn start_verbose() -> Self {
        Self::spawn(Stdio::inherit())
    }

    /// Spawn with stderr captured to a pipe so a test can inspect the host's
    /// log output (e.g. to assert it contains no ANSI escape codes).
    pub fn start_capture_stderr() -> Self {
        Self::spawn(Stdio::piped())
    }

    /// Spawn a server that genuinely has NO sidecars, by starting it in a directory
    /// whose `sharplsp.toml` disables both.
    ///
    /// Initializing without a workspace root is no longer sufficient: since
    /// [SCRIPT-ROUTE-LAZY] the sidecar managers are always constructed (a single file
    /// with no project starts its sidecar lazily on first didOpen), so a request would
    /// reach the sidecar and the "no sidecar" contract would not be under test at all.
    /// Config is the only switch that actually removes them.
    pub fn start_without_sidecars() -> Self {
        let dir = tempfile::tempdir().expect("temp dir for sidecar-less config");
        std::fs::write(
            dir.path().join("sharplsp.toml"),
            "[csharp]\nenabled = false\n\n[fsharp]\nenabled = false\n",
        )
        .expect("write sharplsp.toml");
        let mut client = Self::spawn_in(Stdio::null(), Some(dir.path()));
        client.config_dir = Some(dir);
        client
    }

    pub fn spawn(stderr: Stdio) -> Self {
        Self::spawn_in(stderr, None)
    }

    pub fn spawn_in(stderr: Stdio, cwd: Option<&std::path::Path>) -> Self {
        Self::spawn_in_with_env(stderr, cwd, &[])
    }

    /// Drain the captured stderr pipe to a string. Only meaningful when the
    /// client was created via [`LspClient::start_capture_stderr`] and the
    /// process has exited (call after `wait_with_timeout`).
    pub fn read_stderr_to_string(&mut self) -> String {
        let mut buf = String::new();
        if let Some(mut stderr) = self.stderr.take() {
            drop(stderr.read_to_string(&mut buf));
        }
        buf
    }

    /// Send a JSON-RPC message with proper Content-Length framing.
    pub fn send(&mut self, msg: &Value) {
        let body = serde_json::to_string(msg).unwrap();
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        let stdin = self.stdin.as_mut().expect("stdin closed");
        stdin.write_all(header.as_bytes()).unwrap();
        stdin.write_all(body.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    /// Read one JSON-RPC message from stdout.
    pub fn recv(&mut self) -> Value {
        // Read headers until blank line.
        let mut content_length: usize = 0;
        loop {
            let mut line = String::new();
            let _ = self.reader.read_line(&mut line).unwrap();
            let trimmed = line.trim().to_string();
            if trimmed.is_empty() {
                break;
            }
            if let Some(len_str) = trimmed.strip_prefix("Content-Length: ") {
                content_length = len_str.parse().unwrap();
            }
        }

        assert!(content_length > 0, "no Content-Length header");

        let mut body = vec![0u8; content_length];
        self.reader.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// Send a request and return the response, skipping any
    /// server-initiated notifications (e.g. `publishDiagnostics`).
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = next_id();
        self.send(&with_member(
            json!({"jsonrpc": "2.0", "id": id, "method": method}),
            "params",
            params,
        ));
        loop {
            let msg = self.recv();
            // Notifications have no "id" field — skip them.
            if msg.get("id").is_some() {
                return msg;
            }
        }
    }

    /// Send a notification (no response expected).
    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(&with_member(
            json!({"jsonrpc": "2.0", "method": method}),
            "params",
            params,
        ));
    }

    /// Perform the LSP initialize handshake (no workspace root).
    pub fn initialize(&mut self) -> Value {
        self.initialize_with_root(Value::Null)
    }

    /// Perform the LSP initialize handshake with a workspace root URI.
    pub fn initialize_with_root(&mut self, root_uri: Value) -> Value {
        self.initialize_with_capabilities(root_uri, json!({}))
    }

    /// Perform the LSP initialize handshake declaring specific client
    /// capabilities. Server capabilities depend on them — a client that
    /// declares `textDocument.publishDiagnostics` is not offered the pull
    /// diagnostic provider. [DIAG-LSP-CAPABILITIES-EXCLUSIVE]
    pub fn initialize_with_capabilities(&mut self, root_uri: Value, capabilities: Value) -> Value {
        let params = with_member(json!({"processId": null}), "capabilities", capabilities);
        self.initialize_with_params(with_member(params, "rootUri", root_uri))
    }

    /// Perform the LSP initialize handshake sending `initializationOptions`:
    /// the editor settings a client hands over before any workspace opens.
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]
    pub fn initialize_with_options(&mut self, root_uri: Value, options: Value) -> Value {
        let params = with_member(
            json!({"processId": null, "capabilities": {}}),
            "rootUri",
            root_uri,
        );
        self.initialize_with_params(with_member(params, "initializationOptions", options))
    }

    /// Send `initialize` with `params`, then the `initialized` notification.
    fn initialize_with_params(&mut self, params: Value) -> Value {
        let resp = self.request("initialize", params);
        self.notify("initialized", json!({}));
        resp
    }

    /// Send shutdown request + exit notification.
    pub fn shutdown_and_exit(&mut self) {
        let resp = self.request("shutdown", json!(null));
        assert!(resp.get("error").is_none(), "shutdown failed: {resp}");
        assert_eq!(
            resp["result"],
            Value::Null,
            "shutdown acknowledges with null"
        );
        self.notify("exit", json!(null));
        self.wait_with_timeout();
    }

    /// Open a C# document.
    pub fn open_document(&mut self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "csharp",
                    "version": 1,
                    "text": text,
                }
            }),
        );
    }

    /// Change a document (full sync).
    pub fn change_document(&mut self, uri: &str, version: i32, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }],
            }),
        );
    }

    /// Save a document.
    pub fn save_document(&mut self, uri: &str) {
        self.notify(
            "textDocument/didSave",
            json!({
                "textDocument": { "uri": uri },
            }),
        );
    }

    /// Close a document.
    pub fn close_document(&mut self, uri: &str) {
        self.notify(
            "textDocument/didClose",
            json!({
                "textDocument": { "uri": uri },
            }),
        );
    }

    /// Send a request, collecting all notifications received before the response.
    pub fn request_collecting_notifications(
        &mut self,
        method: &str,
        params: Value,
    ) -> (Value, Vec<Value>) {
        let id = next_id();
        self.send(&with_member(
            json!({"jsonrpc": "2.0", "id": id, "method": method}),
            "params",
            params,
        ));
        let mut notifications = Vec::new();
        loop {
            let msg = self.recv();
            if msg.get("id").is_some() {
                return (msg, notifications);
            }
            notifications.push(msg);
        }
    }

    /// Wait for a notification with the given method (with timeout).
    /// Returns the notification, or panics on timeout.
    pub fn wait_for_notification(&mut self, method: &str, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for notification: {method}"
            );
            let msg = self.recv();
            if msg.get("id").is_some() {
                continue; // skip responses
            }
            if msg.get("method").and_then(|m| m.as_str()) == Some(method) {
                return msg;
            }
        }
    }

    /// Wait for the process to exit (with timeout).
    pub fn wait_with_timeout(&mut self) {
        // Close stdin so the server's IO reader thread gets EOF and can finish.
        drop(self.stdin.take());
        // Graceful shutdown tears down the Roslyn/MSBuild sidecar, whose exit can
        // take several seconds on a loaded CI runner. The budget only needs to be
        // generous enough to distinguish a slow-but-clean exit from a genuine hang,
        // so keep it large; a real deadlock still trips it.
        let result = self
            .child
            .wait_timeout(Duration::from_secs(30))
            .expect("wait failed");
        assert!(result.is_some(), "server did not exit within 30 seconds");
        assert!(
            result.is_some_and(|status| status.success()),
            "the real server must exit successfully after shutdown: {result:?}"
        );
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

fn sharplsp_binary_path() -> PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(resolve_sharplsp_binary_path).clone()
}

fn resolve_sharplsp_binary_path() -> PathBuf {
    std::env::var_os("SHARPLSP_EXECUTABLE_PATH")
        .map(PathBuf::from)
        .map_or_else(
            || absolutize_binary_path(built_sharplsp()),
            absolutize_binary_path,
        )
}

fn absolutize_binary_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }
    let manifest_relative = Path::new(env!("CARGO_MANIFEST_DIR")).join(&path);
    if manifest_relative.exists() {
        return manifest_relative;
    }
    std::env::current_dir()
        .expect("read current dir")
        .join(path)
}

fn launcher_debug(binary: &Path) -> String {
    let cwd = std::env::current_dir().map_or_else(
        |err| format!("unavailable ({err})"),
        |path| path.display().to_string(),
    );
    let raw = std::env::var("SHARPLSP_EXECUTABLE_PATH")
        .unwrap_or_else(|_| built_sharplsp().display().to_string());
    let metadata = launcher_metadata(binary);
    format!(
        "sharplsp launcher: raw={raw} resolved={} cwd={cwd} exists={} {metadata}",
        binary.display(),
        binary.exists(),
    )
}

fn launcher_metadata(binary: &Path) -> String {
    std::fs::metadata(binary).map_or_else(
        |err| format!("metadata_error={err}"),
        |meta| format!("is_file={} len={}", meta.is_file(), meta.len()),
    )
}

/// Panic if `dotnet` CLI is not available. Tests MUST NOT silently skip.
pub fn require_dotnet() {
    assert!(
        std::process::Command::new("dotnet")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
        "dotnet SDK is required — install it before running tests",
    );
}
