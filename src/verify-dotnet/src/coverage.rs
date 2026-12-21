//! Soundness-first .NET compiled-method proof coverage math.
//! Implements [VERIFY-PROOFS], [VERIFY-INVARIANTS-SOUNDNESS], and
//! [VERIFY-ECOSYSTEM-LEANTESTING].
//!
//! Directly implements the theorems proved in `src/proofs/VerificationState.lean`:
//! - `stale_never_effectively_proved` and `running_never_effectively_proved`
//! - `model_only_never_increases_method_coverage`
//! - `generated_test_never_increases_method_coverage`
//! - `drifted_bridge_never_counts_proved`
//! - `mismatched_revision_never_counts_proved`
//! - `method_coverage_iff`

/// Where a .NET verification evidence item originates (`EvidenceOrigin` in Lean).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceOrigin {
    /// Linked directly to a compiled F# or C# method via a code bridge.
    BridgedMethod {
        /// True when the source anchor or contract drifted from the proof.
        drifted: bool,
        /// True when the verified assembly/source revision matches current code.
        revision_matches: bool,
    },
    /// Standalone `.muro` or `.lean` model proof with no .NET code bridge.
    ModelOnly,
    /// Generated differential or xUnit test (e.g. Muro F#/C# test, `LeanTesting` vector).
    GeneratedTest,
}

/// Target .NET language of a bridged method (F# first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DotNetLanguage {
    /// F# source file (`.fs`, `.fsi`, `.fsx`).
    FSharp,
    /// C# source file (`.cs`, `.csx`).
    CSharp,
}

/// Soundness-first outcome shared by `LeanTesting` and `LeanCIL` bridges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeOutcome {
    /// Kernel-proved, non-drifted, matching revision, zero `sorry`, zero custom axioms.
    Proved,
    /// Refuted or failed proof check.
    Failed,
    /// Unknown due to unsolved `sorry`/`admit`.
    Hole,
    /// Unknown due to non-standard axiom dependency.
    AxiomDependency,
    /// Unknown due to anchor drift (`LT0001`–`LT0004`) or stale assembly/revision.
    DriftedOrStale {
        /// Diagnostic code (e.g. `LT0002` or `LEANCIL_STALE`).
        code: String,
        /// Human-readable drift/staleness reason.
        reason: String,
    },
    /// Unknown due to missing evidence.
    MissingEvidence,
}

/// Default `true` helper for `serde` revision flags.
#[must_use]
pub const fn default_true() -> bool {
    true
}

/// Shared soundness-first bridge classifier: `sorry`, custom axioms, drift, and
/// stale revisions NEVER resolve to [`BridgeOutcome::Proved`].
#[must_use]
pub fn classify_bridge_status(
    status: &str,
    has_sorry: bool,
    axioms: &[String],
    stale_or_drifted: Option<(String, String)>,
) -> BridgeOutcome {
    if status.eq_ignore_ascii_case("failed") {
        return BridgeOutcome::Failed;
    }
    if has_sorry {
        return BridgeOutcome::Hole;
    }
    if !axioms.is_empty() {
        return BridgeOutcome::AxiomDependency;
    }
    if let Some((code, reason)) = stale_or_drifted {
        return BridgeOutcome::DriftedOrStale { code, reason };
    }
    if status.eq_ignore_ascii_case("proved") {
        BridgeOutcome::Proved
    } else {
        BridgeOutcome::MissingEvidence
    }
}

/// One evidence record evaluated for .NET method coverage (`MethodEvidence` in Lean).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodEvidence {
    /// True iff the underlying verifier verdict is `Proved` (no holes, no custom axioms).
    pub proved: bool,
    /// True iff freshness is `Current` (never `Running` or `Stale`).
    pub current: bool,
    /// Link origin separating bridged methods from model-only proofs and generated tests.
    pub origin: EvidenceOrigin,
}

/// Aggregated .NET compiled-method proof coverage metrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodCoverageMetrics {
    /// Total compiled .NET methods in the denominator (including unproved methods).
    pub total_methods: usize,
    /// Methods legitimately proved under `counts_toward_method_coverage`.
    pub proved_methods: usize,
    /// Bridged methods whose source anchor or contract drifted.
    pub drifted_links: usize,
    /// Integer percentage in `0..=100`.
    pub coverage_percent: u64,
}

/// Whether an evidence item may increment .NET compiled-method proof coverage.
/// Implements `countsTowardMethodCoverage` in `src/proofs/VerificationState.lean`.
#[must_use]
pub const fn counts_toward_method_coverage(evidence: MethodEvidence) -> bool {
    match evidence.origin {
        EvidenceOrigin::BridgedMethod {
            drifted,
            revision_matches,
        } => evidence.proved && evidence.current && !drifted && revision_matches,
        EvidenceOrigin::ModelOnly | EvidenceOrigin::GeneratedTest => false,
    }
}

/// Count how many items legitimately contribute to .NET method proof coverage.
/// Implements `provedMethodCount` in `src/proofs/VerificationState.lean`.
#[must_use]
pub fn proved_method_count(items: &[MethodEvidence]) -> usize {
    items
        .iter()
        .copied()
        .filter(|item| counts_toward_method_coverage(*item))
        .count()
}

/// Integer coverage percentage in `0..=100`, safe on zero denominator and overflow.
#[must_use]
pub fn coverage_percent(proved_methods: usize, total_methods: usize) -> u64 {
    let proved = u64::try_from(proved_methods).unwrap_or(u64::MAX);
    let total = u64::try_from(total_methods).unwrap_or(u64::MAX);
    proved
        .saturating_mul(100)
        .checked_div(total)
        .unwrap_or(0)
        .min(100)
}

/// Compute .NET method proof coverage against `total_methods` in the denominator.
#[must_use]
pub fn compute_coverage(items: &[MethodEvidence], total_methods: usize) -> MethodCoverageMetrics {
    let proved_methods = proved_method_count(items).min(total_methods);
    let drifted_links = items
        .iter()
        .filter(|item| {
            matches!(
                item.origin,
                EvidenceOrigin::BridgedMethod { drifted: true, .. }
            )
        })
        .count();
    MethodCoverageMetrics {
        total_methods,
        proved_methods,
        drifted_links,
        coverage_percent: coverage_percent(proved_methods, total_methods),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exhaustively verify every combination matches `method_coverage_iff` from
    /// `src/proofs/VerificationState.lean`.
    #[test]
    fn exhaustive_conformance_with_lean_method_coverage_iff() {
        let origins = [
            EvidenceOrigin::BridgedMethod {
                drifted: false,
                revision_matches: true,
            },
            EvidenceOrigin::BridgedMethod {
                drifted: true,
                revision_matches: true,
            },
            EvidenceOrigin::BridgedMethod {
                drifted: false,
                revision_matches: false,
            },
            EvidenceOrigin::BridgedMethod {
                drifted: true,
                revision_matches: false,
            },
            EvidenceOrigin::ModelOnly,
            EvidenceOrigin::GeneratedTest,
        ];
        for proved in [false, true] {
            for current in [false, true] {
                for origin in origins {
                    let ev = MethodEvidence {
                        proved,
                        current,
                        origin,
                    };
                    let expected = proved
                        && current
                        && origin
                            == EvidenceOrigin::BridgedMethod {
                                drifted: false,
                                revision_matches: true,
                            };
                    assert_eq!(
                        counts_toward_method_coverage(ev),
                        expected,
                        "mismatch for {ev:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn adding_model_only_or_generated_tests_never_increases_method_coverage() {
        let base = vec![MethodEvidence {
            proved: true,
            current: true,
            origin: EvidenceOrigin::BridgedMethod {
                drifted: false,
                revision_matches: true,
            },
        }];
        let mut with_extras = base.clone();
        with_extras.push(MethodEvidence {
            proved: true,
            current: true,
            origin: EvidenceOrigin::ModelOnly,
        });
        with_extras.push(MethodEvidence {
            proved: true,
            current: true,
            origin: EvidenceOrigin::GeneratedTest,
        });
        with_extras.push(MethodEvidence {
            proved: true,
            current: false,
            origin: EvidenceOrigin::BridgedMethod {
                drifted: false,
                revision_matches: true,
            },
        });
        assert_eq!(proved_method_count(&base), 1);
        assert_eq!(proved_method_count(&with_extras), 1);
        let metrics = compute_coverage(&with_extras, 4);
        assert_eq!(metrics.proved_methods, 1);
        assert_eq!(metrics.total_methods, 4);
        assert_eq!(metrics.coverage_percent, 25);
        assert_eq!(coverage_percent(0, 0), 0);
    }
}
