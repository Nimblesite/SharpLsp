//! `[verify]` formal verification configuration. Implements [VERIFY-CONFIG].
//!
//! The file schema only: the host turns it into the engine's runtime
//! configuration when it mounts `lspkit_server::verify::VerificationService`
//! ([VERIFY-ARCHITECTURE-LSP]). Every key is strict — an unknown verifier, a zero
//! timeout or a zero fuel budget is a configuration error, never a silent default.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Muro's own default reduction fuel (`muro check --fuel`).
pub const DEFAULT_FUEL: u64 = 2000;

/// Default per-file verification timeout in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Every proof system the host mounts, in display-name order ([VERIFY-GENERIC-OPEN]).
/// A new system is one variant here and one backend in [`crate::verifiers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VerifierId {
    /// Lean 4 files, with the `sorry`/axiom audit ([VERIFY-ADAPTERS-LEAN]).
    Lean,
    /// Lean theorems tied to .NET methods ([VERIFY-ADAPTERS-LEANTESTING]).
    LeanTesting,
    /// Muro books ([VERIFY-ADAPTERS-MURO]).
    Muro,
    /// Osprey sources and projects ([VERIFY-ADAPTERS-OSPREY]).
    Osprey,
}

impl VerifierId {
    /// The ID `sharplsp.toml`, the engine and the editors share.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lean => "lean",
            Self::LeanTesting => "leantesting",
            Self::Muro => "muro",
            Self::Osprey => "osprey",
        }
    }
}

/// The `[verify]` table.
///
/// ```toml
/// [verify]
/// verifiers = []                  # empty = whichever systems the workspace has files for
/// verify_on_save = true
/// timeout_secs = 30
/// install_tools = true            # false in any configuration layer turns installing off
///
/// [verify.paths]                  # one executable per system; absent = PATH lookup
/// osprey = "/opt/osprey/bin/osprey"
///
/// [verify.options.muro]           # what only one system understands
/// fuel = 2000
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerifyConfig {
    /// Explicitly enabled verifiers; empty auto-activates only those whose files exist
    /// ([VERIFY-INVARIANTS-FOOTPRINT]).
    pub verifiers: Vec<VerifierId>,
    /// Re-verify open proof files on save.
    pub verify_on_save: bool,
    /// Per-file verification timeout in seconds; must be positive.
    pub timeout_secs: u64,
    /// Install a system's pinned checker when it is needed and missing ([VERIFY-INSTALL]).
    pub install_tools: bool,
    /// Explicit tool binaries, ignored in an untrusted workspace ([VERIFY-INVARIANTS-SAFETY]).
    pub paths: BTreeMap<VerifierId, String>,
    /// Settings a single system understands, kept apart from the shared ones
    /// ([VERIFY-GENERIC-SETTINGS]).
    pub options: VerifyOptions,
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            verifiers: Vec::new(),
            verify_on_save: true,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            install_tools: true,
            paths: BTreeMap::new(),
            options: VerifyOptions::default(),
        }
    }
}

/// `[verify.options.<system>]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerifyOptions {
    /// `[verify.options.muro]`.
    pub muro: MuroOptions,
}

/// `[verify.options.muro]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MuroOptions {
    /// Reduction fuel budget (`muro check --fuel`); must be positive.
    pub fuel: u64,
}

impl Default for MuroOptions {
    fn default() -> Self {
        Self { fuel: DEFAULT_FUEL }
    }
}

impl VerifyConfig {
    /// Reject values serde cannot: non-positive budgets, duplicate verifiers and
    /// paths carrying control characters or surrounding whitespace.
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.timeout_secs > 0,
            "verify.timeout_secs must be positive"
        );
        anyhow::ensure!(
            self.options.muro.fuel > 0,
            "verify.options.muro.fuel must be positive"
        );
        let mut seen = self.verifiers.clone();
        seen.sort_unstable();
        seen.dedup();
        anyhow::ensure!(
            seen.len() == self.verifiers.len(),
            "verify.verifiers must not repeat a verifier"
        );
        self.paths
            .iter()
            .try_for_each(|(id, path)| validate_path(*id, path))
    }
}

/// Paths are executables: no control characters, no stray whitespace.
fn validate_path(id: VerifierId, path: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.trim() == path && !path.chars().any(char::is_control),
        "verify.paths.{} must not contain control characters or surrounding whitespace",
        id.name()
    );
    Ok(())
}

#[cfg(test)]
#[path = "config_verify_tests.rs"]
mod tests;
