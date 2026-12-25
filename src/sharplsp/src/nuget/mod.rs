//! `NuGet` package management — wraps the nuget.org API and `dotnet` CLI.
//!
//! All `NuGet` operations live in the Rust LSP host (Tier 1). The extension
//! is a thin UI shell that sends `sharplsp/nuget/*` custom requests.

pub mod anchor;
pub mod cache;
pub mod cli;
pub mod consolidate;
pub mod dependencies;
pub mod edit;
pub mod handlers;
mod installed;
pub mod lanes;
pub(crate) mod off_loop;
pub mod parse;
mod restore_job;
pub mod search;
pub mod sources;
pub mod targets;
pub mod types;
pub mod unused;
pub mod update;
pub mod version_range;
pub mod vulnerability;

use std::collections::HashMap;

use crate::config_nuget::VulnerabilityConfig;
use crate::signal::Signal;

/// Package feeds, scans and restores. [SHARPLSP-ARCHITECTURE-STATE]
#[derive(Default)]
pub(crate) struct Packages {
    /// What the feeds answered.
    feeds: cache::Feeds,
    /// The lane each directory's restores take in turn.
    lanes: Signal<HashMap<String, lanes::Lane>>,
    /// Workspace opens may restore concurrently. A restore after a package edit
    /// waits for those opens so their older inputs cannot replace its assets.
    /// [PKG-VULN-DIAG]
    pub(crate) workspace_restores: tokio::sync::RwLock<()>,
    /// Each project's vulnerable-package scan.
    scans: Signal<HashMap<String, vulnerability::ScanState>>,
    /// The live severity mapping ([PKG-VULN-SEVERITY]).
    severities: Signal<VulnerabilityConfig>,
}
