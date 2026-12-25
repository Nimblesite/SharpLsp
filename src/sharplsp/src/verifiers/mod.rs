//! The proof systems `SharpLsp` mounts beside the engine's own, and what every one of
//! them must offer the generic UI: a backend and a starter. Adding a system is one
//! module here and one [`VerifierId`]; no editor changes ([VERIFY-GENERIC-NO-IDS]).
//! Implements [VERIFY-GENERIC], [VERIFY-GENERIC-OPEN].

use std::path::Path;
use std::sync::Arc;

use lspkit_server::verify::adapters::{LeanBackend, MuroBackend};
use lspkit_server::verify::wire::{
    DiagnosticSeverityKind, Freshness, ObligationKind, SourceLocation, SourceRange, UnknownReason,
    Verdict, VerificationObligation, VerifyDiagnostic, VerifyFileParams,
};
use lspkit_server::verify::{VerifierBackend, VerifyError};

use crate::config_verify::VerifierId;
use crate::proof_origin::TestOrigin;

pub mod generated_tests;
pub mod install;
pub mod leantesting;
mod muro;
pub mod osprey;
pub mod starter;

/// Every system's backend.
pub fn backends() -> [(VerifierId, Arc<dyn VerifierBackend>); 4] {
    [
        (VerifierId::Lean, Arc::new(LeanBackend::new())),
        (
            VerifierId::LeanTesting,
            Arc::new(leantesting::LeanTestingBackend),
        ),
        (VerifierId::Muro, Arc::new(MuroBackend::new())),
        (VerifierId::Osprey, Arc::new(osprey::OspreyBackend)),
    ]
}

/// Whether checking `file` with `system` runs code the workspace holds, which only a
/// trusted workspace may ([VERIFY-INVARIANTS-SAFETY]).
pub fn runs_workspace_code(system: VerifierId, file: &Path) -> bool {
    match system {
        VerifierId::Lean | VerifierId::LeanTesting => true,
        VerifierId::Muro => false,
        VerifierId::Osprey => osprey::project_of(file).is_some(),
    }
}

/// How to find what a test checks, for every system that writes tests. No two systems mark
/// their tests alike, so the order decides nothing.
pub const TEST_ORIGINS: [TestOrigin; 2] = [leantesting::origin::test_origin, muro::test_origin];

/// Whether an edit to `edited` can change a verdict about `proof` although no reported
/// location names it: both are sources of one project its system checks as a whole.
pub fn shares_project(proof: &Path, edited: &Path) -> bool {
    osprey::shares_project(proof, edited) || leantesting::shares_project(proof, edited)
}

/// `Unknown` for `reason`.
const fn unknown(reason: UnknownReason) -> Verdict {
    Verdict::Unknown { reason }
}

/// The whole of zero-based lines `start..=end`.
const fn lines(start: i64, end: i64) -> SourceRange {
    SourceRange {
        start_line: start,
        start_col: 0,
        end_line: end,
        end_col: 0,
    }
}

/// `value` as the wire's signed count.
fn count(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// The zero-based line of a one-based `line`.
fn zero_based(line: i64) -> i64 {
    line.saturating_sub(1).max(0)
}

/// What an adapter knows about one guarantee; the rest of the wire row is constant.
struct Finding {
    /// Name shown for the guarantee, unique with its line inside the file.
    name: String,
    /// Obligation category.
    kind: ObligationKind,
    /// The verdict its system's own checker supports.
    verdict: Verdict,
    /// Normalised path of the file that states it.
    file: String,
    /// Where it is stated.
    range: SourceRange,
    /// What it promises, in the author's words.
    detail: Option<String>,
    /// Why it is not proved.
    reason: Option<String>,
}

impl Finding {
    /// The wire row for `system`.
    fn into_obligation(self, system: VerifierId) -> VerificationObligation {
        let id = system.name();
        VerificationObligation {
            id: format!("{id}:{}:{}:{}", self.file, self.range.start_line, self.name),
            name: self.name,
            verifier_id: id.to_owned(),
            kind: self.kind,
            verdict: self.verdict,
            freshness: Freshness::Current,
            file_path: self.file,
            range: self.range,
            detail: self.detail,
            reason: self.reason,
            doc: None,
            axioms: Vec::new(),
            duration_ms: None,
            fuel_used: None,
            has_hole: false,
            parties: Vec::new(),
            bridge: None,
        }
    }
}

/// A diagnostic from `system`, pointing at `related` when the cause is elsewhere.
fn problem(
    system: VerifierId,
    severity: DiagnosticSeverityKind,
    message: String,
    range: SourceRange,
    related: Vec<SourceLocation>,
) -> VerifyDiagnostic {
    VerifyDiagnostic {
        message,
        severity,
        code: Some(system.name().to_owned()),
        range,
        related,
    }
}

/// The text of `file` on disk, which is what a whole-project check reads: unsaved text
/// would be reported on without having been checked.
fn saved_text(file: &Path, params: &VerifyFileParams) -> Result<String, VerifyError> {
    let disk = std::fs::read_to_string(file)
        .map_err(|error| VerifyError::Other(format!("cannot read {}: {error}", file.display())))?;
    if params.content.as_ref().is_some_and(|text| *text != disk) {
        return Err(VerifyError::InvalidParams(
            "save the file first: its whole project is checked from disk".to_owned(),
        ));
    }
    Ok(disk)
}

/// The verdict tables `src/proofs/VerifierVerdicts.lean` proves, for the tests that hold the
/// shipped functions to them ([VERIFY-PROOFS]).
#[cfg(test)]
const PROVED_TABLES: &str =
    include_str!("../../../../docs/models/verifier-verdicts-conformance.json");

/// The rows proved about `rule`; there are `count`.
#[cfg(test)]
pub(crate) fn proved(rule: &str, count: usize) -> anyhow::Result<Vec<serde_json::Value>> {
    let mut tables: serde_json::Value = serde_json::from_str(PROVED_TABLES)?;
    let rows: Vec<serde_json::Value> = serde_json::from_value(tables[rule].take())?;
    anyhow::ensure!(rows.len() == count, "{rule}: {} rows", rows.len());
    Ok(rows)
}

#[cfg(test)]
#[path = "workflow_tests.rs"]
mod workflow_tests;
