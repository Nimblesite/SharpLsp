//! The root of the host's state. Implements [SHARPLSP-ARCHITECTURE-STATE].
//!
//! `run_server` builds one root per connection and every handler is handed it, so nothing
//! is global: two roots in one process, as in tests, share nothing. Each feature
//! owns the type of its own part and this module only gathers them.

use std::ops::Deref;
use std::sync::Arc;

use lspkit_server::Outbound;

use crate::config::{AnalyzersConfig, SharpLspConfig};
use crate::signal::Signal;
use crate::telemetry::Instruments;
use crate::vfs::Vfs;
use crate::{
    code_actions, diagnostics, explorer_cache, nuget, pull_diagnostics, semantic, semantic_memo,
    semantic_tokens, target_framework, templates,
};

/// Everything the host remembers about one connection.
#[derive(Default)]
pub(crate) struct HostState {
    /// The editor's open documents.
    pub(crate) vfs: Vfs,
    /// What requests are measured with; `None` while export is off.
    pub(crate) instruments: Option<Instruments>,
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
}

/// A handle on the root, cloned into every task that outlives its request.
#[derive(Clone, Default)]
pub(crate) struct Host(Arc<HostState>);

impl Host {
    /// A root measured with `instruments`.
    pub(crate) fn new(instruments: Option<Instruments>) -> Self {
        Self(Arc::new(HostState {
            instruments,
            ..HostState::default()
        }))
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
