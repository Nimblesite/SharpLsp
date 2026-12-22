//! The root of the host's state. Implements [SHARPLSP-ARCHITECTURE-STATE].
//!
//! `run_server` builds one root per connection and every handler is handed it, so nothing
//! is global: two roots in one process, as in tests, share nothing. Each feature
//! owns the type of its own part and this module only gathers them.

use std::ops::Deref;
use std::sync::Arc;

use lspkit_server::Outbound;
use lspkit_server::verify::wire::VerificationWorkspaceReport;

use crate::config::{AnalyzersConfig, SharpLspConfig};
use crate::signal::Signal;
use crate::telemetry::Instruments;
use crate::utils;
use crate::vfs::Vfs;
use crate::{
    code_actions, diagnostics, explorer_cache, nuget, pull_diagnostics, semantic, semantic_memo,
    semantic_tokens, target_framework, templates, verifiers,
};

/// Callback that swaps the host's live `EnvFilter` without restart (#564).
pub(crate) type LogReload = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Everything the host remembers about one connection.
#[derive(Default)]
pub(crate) struct HostState {
    /// The editor's open documents.
    pub(crate) vfs: Vfs,
    /// What requests are measured with; `None` while export is off.
    pub(crate) instruments: Option<Instruments>,
    /// Live tracing filter reloader installed by `main` (#564).
    pub(crate) log_reload: Option<LogReload>,
    /// Serilog minimum level forwarded to sidecars at spawn and on live config change (#564).
    pub(crate) sidecar_log_level: Signal<String>,
    /// Requests the host sent the editor that await an answer.
    pub(crate) outbound: Outbound,
    /// The refreshes the editor accepts, and how many were asked.
    pub(crate) refreshes: Signal<target_framework::Refreshes>,
    /// The live `[analyzers]` policy.
    pub(crate) analyzers: Signal<AnalyzersConfig>,
    /// `fsharp.script_arguments`, sent to the compilers with their configuration.
    pub(crate) script_arguments: Signal<Vec<String>>,
    /// The file types read as templates.
    pub(crate) templates: templates::Templates,
    /// Sidecar endpoints named so far.
    pub(crate) endpoints: Signal<u64>,
    /// The Solution Explorer's cached compiler answers.
    pub(crate) explorer: Signal<explorer_cache::Explorer>,
    /// Memoized semantic answers.
    pub(crate) memo: semantic_memo::Memo,
    /// Each document's last semantic tokens.
    pub(crate) tokens: Signal<semantic_tokens::TokenCache>,
    /// The order requests and edits arrived in.
    pub(crate) requests: semantic::requests::Requests,
    /// Running fix-alls.
    pub(crate) fix_all: code_actions::progress::FixAlls,
    /// Package feeds, scans and restores.
    pub(crate) nuget: nuget::Packages,
    /// Pull diagnostics of the selected workspace.
    pub(crate) pull: pull_diagnostics::state::Pull,
    /// Which pushed diagnostics may still publish.
    pub(crate) gate: Signal<diagnostics::gate::Gate>,
    /// Whether the editor marked this workspace trusted; fails closed (`false`)
    /// until explicitly granted ([VERIFY-INVARIANTS-SAFETY]).
    pub(crate) workspace_trusted: Signal<bool>,
    /// The latest verification results; `None` until something was verified
    /// ([VERIFY-ARCHITECTURE-LSP]).
    pub(crate) verification: Signal<Option<Arc<VerificationWorkspaceReport>>>,
    /// The checkers being installed, and what the user was told about those that could not be
    /// ([VERIFY-INSTALL]).
    pub(crate) installs: verifiers::install::Installs,
    /// Most recently active editor file path, used to prioritize project loading
    /// ([PERF-PROGRESSIVE-LOAD]).
    pub(crate) active_document: Signal<Option<String>>,
}

/// A handle on the root, cloned into every task that outlives its request.
#[derive(Clone, Default)]
pub(crate) struct Host(Arc<HostState>);

/// A [`Host`] that lets go of the root.
#[derive(Clone)]
pub(crate) struct WeakHost(std::sync::Weak<HostState>);

impl WeakHost {
    /// The root, while its connection lasts.
    pub(crate) fn host(&self) -> Option<Host> {
        self.0.upgrade().map(Host)
    }
}

impl Host {
    /// A root measured with `instruments`, a live log reloader, and the initial
    /// Serilog level for spawned sidecars ([SIDECAR-OBSERVABILITY], #564).
    pub(crate) fn with_logging(
        instruments: Option<Instruments>,
        log_reload: Option<LogReload>,
        initial_sidecar_log_level: &str,
    ) -> Self {
        Self(Arc::new(HostState {
            instruments,
            log_reload,
            sidecar_log_level: Signal::new(initial_sidecar_log_level.to_owned()),
            ..HostState::default()
        }))
    }

    /// A handle for a task the root itself owns: it never keeps the root alive.
    pub(crate) fn weak(&self) -> WeakHost {
        WeakHost(Arc::downgrade(&self.0))
    }

    /// The current Serilog minimum level name for sidecar spawns and live updates (#564).
    pub(crate) fn sidecar_log_level(&self) -> String {
        let level = self.sidecar_log_level.get();
        if level.is_empty() {
            "Information".to_owned()
        } else {
            level
        }
    }

    /// Apply a host logging mode or directive live, updating both the tracing
    /// filter reloader (when installed) and the sidecar level signal (#564).
    pub(crate) fn apply_log_level(&self, level: &str) -> bool {
        let directive = utils::log_filter_directive(Some(level));
        let sidecar = utils::sidecar_log_level_for(level);
        let _previous = self.sidecar_log_level.set(sidecar.to_owned());
        self.log_reload
            .as_ref()
            .is_none_or(|reload| reload(&directive))
    }

    /// Apply the settings compilers and routing read live.
    pub(crate) fn configure(&self, config: &SharpLspConfig) {
        let _debounce = self.requests.debounce_ms.set(config.server.debounce_ms);
        let _arguments = self
            .script_arguments
            .set(config.fsharp.script_arguments.clone());
        self.templates.configure(&config.templates.extensions);
    }

    /// Record whether the editor trusts workspace-configured tool paths
    /// ([VERIFY-INVARIANTS-SAFETY]).
    pub(crate) fn set_workspace_trusted(&self, trusted: bool) {
        let _previous = self.workspace_trusted.set(trusted);
    }

    /// Record the active editor document path for active-project-first load ordering
    /// ([PERF-PROGRESSIVE-LOAD]).
    pub(crate) fn set_active_document(&self, path: Option<String>) {
        let cleaned = path.filter(|value| !value.trim().is_empty());
        let _previous = self.active_document.set(cleaned);
    }
}

impl Deref for Host {
    type Target = HostState;

    fn deref(&self) -> &HostState {
        &self.0
    }
}

#[cfg(test)]
#[path = "host_state_tests.rs"]
mod tests;
