//! `[verify]` formal verification configuration. Implements [VERIFY-CONFIG].
//!
//! The file schema only: the host turns it into the engine's runtime
//! configuration when it mounts `lspkit_server::verify::VerificationService`
//! ([VERIFY-ARCHITECTURE-LSP]). Every key is strict — an unknown verifier, a zero
//! timeout or a zero fuel budget is a configuration error, never a silent default.

use serde::{Deserialize, Serialize};

/// Muro's own default reduction fuel (`muro check --fuel`, v0.28.23).
pub const DEFAULT_FUEL: u64 = 2000;

/// Default per-file verification timeout in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Every verifier v1 supports ([VERIFY-ECOSYSTEM], RULINGS R2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VerifierId {
    /// Muro books (`.muro`), checked by `muro check --json` ([VERIFY-ADAPTERS-MURO]).
    Muro,
    /// Lean 4 batch check with the `sorry`/axiom audit ([VERIFY-ADAPTERS-LEAN]).
    Lean,
    /// `LeanTesting` manifests bridged onto F# and C# methods ([VERIFY-ADAPTERS-LEANTESTING]).
    Leantesting,
    /// `LeanCIL` `verified.json` over compiled F# and C# assemblies ([VERIFY-ADAPTERS-LEANCIL]).
    Leancil,
    /// Sizzle contracts on C# methods only ([VERIFY-ADAPTERS-SIZZLE]).
    Sizzle,
}

/// The `[verify]` table.
///
/// ```toml
/// [verify]
/// verifiers = ["muro", "lean"]   # empty = auto-detect from workspace files
/// verify_on_save = true
/// timeout_secs = 30
/// default_fuel = 2000
/// generate_tests_on_verify = false
///
/// [verify.paths]
/// muro = "/opt/muro/bin/muro"     # empty = PATH lookup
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
    /// Muro reduction fuel budget (`--fuel`); must be positive.
    pub default_fuel: u64,
    /// Emit generated F#/C# tests during Muro verification runs.
    pub generate_tests_on_verify: bool,
    /// Explicit tool binaries, ignored in an untrusted workspace ([VERIFY-INVARIANTS-SAFETY]).
    pub paths: VerifyToolPaths,
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            verifiers: Vec::new(),
            verify_on_save: true,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            default_fuel: DEFAULT_FUEL,
            generate_tests_on_verify: false,
            paths: VerifyToolPaths::default(),
        }
    }
}

/// `[verify.paths]`: an empty path means "find it on `PATH`".
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerifyToolPaths {
    /// `muro` executable.
    pub muro: String,
    /// `lean` executable.
    pub lean: String,
    /// `lake` executable.
    pub lake: String,
    /// `leantesting` executable.
    pub leantesting: String,
    /// `leancil` executable.
    pub leancil: String,
    /// `sizzle` executable.
    pub sizzle: String,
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
            self.default_fuel > 0,
            "verify.default_fuel must be positive"
        );
        let mut seen = self.verifiers.clone();
        seen.sort_unstable();
        seen.dedup();
        anyhow::ensure!(
            seen.len() == self.verifiers.len(),
            "verify.verifiers must not repeat a verifier"
        );
        self.paths.validate()
    }
}

impl VerifyToolPaths {
    /// Every configured path, keyed by its tool name.
    pub fn entries(&self) -> [(&'static str, &str); 6] {
        [
            ("muro", &self.muro),
            ("lean", &self.lean),
            ("lake", &self.lake),
            ("leantesting", &self.leantesting),
            ("leancil", &self.leancil),
            ("sizzle", &self.sizzle),
        ]
    }

    /// Paths are executables: no control characters, no stray whitespace.
    fn validate(&self) -> anyhow::Result<()> {
        self.entries().into_iter().try_for_each(|(tool, path)| {
            anyhow::ensure!(
                path.trim() == path && !path.chars().any(char::is_control),
                "verify.paths.{tool} must not contain control characters or surrounding whitespace"
            );
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "config_verify_tests.rs"]
mod tests;
