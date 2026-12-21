//! `LeanCIL` (`verified.json`) parser and compiled F#/C# `.dll` method bridge.
//! Implements [VERIFY-ADAPTERS-LEANCIL].
//!
//! `LeanCIL` verifies compiled .NET CIL bytecode in Lean 4, so F# and C#
//! assemblies are handled identically. `LeanCIL` emits proofs (never SMT
//! counterexamples).

use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use crate::coverage::{
    BridgeOutcome, DotNetLanguage, EvidenceOrigin, MethodCoverageMetrics, MethodEvidence,
    classify_bridge_status, compute_coverage, default_true,
};
use crate::paths;

/// Raw `verified.json` file produced by `LeanCIL`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawVerifiedJson {
    /// Compiled Release `.dll` path verified by `LeanCIL`.
    assembly: String,
    /// True when the verified `.dll` hash/revision matches current sources.
    #[serde(default = "default_true")]
    assembly_revision_matches: bool,
    /// Total compiled methods in the assembly (optional; defaults to `methods.len()`).
    #[serde(default)]
    total_methods: Option<usize>,
    /// Per-method verification results.
    #[serde(default)]
    methods: Vec<RawCilMethod>,
}

/// One method entry inside `verified.json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCilMethod {
    /// Fully qualified CIL method name (e.g. `Ledger.Limits::clamp`).
    method: String,
    /// Source file path (`.fs` or `.cs`).
    source_file: String,
    /// Start line in `source_file`.
    #[serde(default)]
    source_line: u32,
    /// Lean 4 theorem file proving this CIL method.
    theorem_file: String,
    /// Line in `theorem_file`.
    #[serde(default)]
    theorem_line: u32,
    /// Lean theorem name.
    theorem_name: String,
    /// Raw status (`"proved"`, `"failed"`, `"unknown"`).
    #[serde(default)]
    status: String,
    /// Optional human-readable guarantee summary.
    #[serde(default)]
    guarantee: Option<String>,
    /// Optional assumption list.
    #[serde(default)]
    assumptions: Vec<String>,
    /// True when Lean reported `sorry`/`admit`.
    #[serde(default)]
    has_sorry: bool,
    /// Non-standard axioms used by the theorem.
    #[serde(default)]
    axioms: Vec<String>,
}

/// One analyzed F# or C# CIL method proof entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeanCilMethod {
    /// Fully qualified CIL method symbol.
    pub method: String,
    /// Detected F# or C# language.
    pub language: DotNetLanguage,
    /// Normalized source file path.
    pub source_file: String,
    /// Line in `source_file`.
    pub source_line: u32,
    /// Normalized Lean theorem file path.
    pub theorem_file: String,
    /// Line in `theorem_file`.
    pub theorem_line: u32,
    /// Lean theorem identifier.
    pub theorem_name: String,
    /// Soundness-classified outcome.
    pub outcome: BridgeOutcome,
    /// Optional guarantee description.
    pub guarantee: Option<String>,
    /// Assumptions documented by the theorem.
    pub assumptions: Vec<String>,
    /// Non-standard axioms, if any.
    pub axioms: Vec<String>,
}

/// Complete analyzed `LeanCIL` assembly report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeanCilReport {
    /// Normalized path to `verified.json`.
    pub report_path: String,
    /// Normalized path to the compiled `.dll`.
    pub assembly_path: String,
    /// True when the assembly revision matches current sources.
    pub assembly_revision_matches: bool,
    /// Analyzed F#/C# CIL methods.
    pub methods: Vec<LeanCilMethod>,
    /// Soundness-first method coverage metrics.
    pub coverage: MethodCoverageMetrics,
}

/// True when `path` is a `LeanCIL` `verified.json` report.
#[must_use]
pub fn is_leancil_report(path: &Path) -> bool {
    paths::has_file_name(path, "verified.json")
}

/// Parse and analyze a `LeanCIL` `verified.json` file.
///
/// # Errors
/// Returns an error if the report cannot be read or deserialized.
pub fn analyze_verified_json(report_path: &Path) -> Result<LeanCilReport> {
    let raw: RawVerifiedJson = paths::read_json(report_path)?;
    let base_dir = paths::parent_dir(report_path);
    let assembly_path =
        paths::normalize_string(&paths::resolve_normalized(&raw.assembly, base_dir));
    let rev_ok = raw.assembly_revision_matches;
    let methods: Vec<LeanCilMethod> = raw
        .methods
        .into_iter()
        .map(|entry| analyze_method(entry, base_dir, rev_ok))
        .collect();
    let total = raw
        .total_methods
        .unwrap_or(methods.len())
        .max(methods.len());
    let evidence: Vec<MethodEvidence> = methods
        .iter()
        .map(|m| MethodEvidence {
            proved: m.outcome == BridgeOutcome::Proved,
            current: rev_ok,
            origin: EvidenceOrigin::BridgedMethod {
                drifted: false,
                revision_matches: rev_ok,
            },
        })
        .collect();
    Ok(LeanCilReport {
        report_path: paths::normalize_string(report_path),
        assembly_path,
        assembly_revision_matches: rev_ok,
        methods,
        coverage: compute_coverage(&evidence, total),
    })
}

/// Classify one raw CIL method entry.
fn analyze_method(raw: RawCilMethod, base_dir: Option<&Path>, rev_ok: bool) -> LeanCilMethod {
    let source_path = paths::resolve_normalized(&raw.source_file, base_dir);
    let theorem_path = paths::resolve_normalized(&raw.theorem_file, base_dir);
    let language = paths::dotnet_language_of(&source_path).unwrap_or(DotNetLanguage::FSharp);
    let stale_info = (!rev_ok).then(|| {
        (
            "LEANCIL_STALE".to_owned(),
            "compiled assembly revision does not match current sources".to_owned(),
        )
    });
    let outcome = classify_bridge_status(&raw.status, raw.has_sorry, &raw.axioms, stale_info);
    LeanCilMethod {
        method: raw.method,
        language,
        source_file: paths::normalize_string(&source_path),
        source_line: raw.source_line,
        theorem_file: paths::normalize_string(&theorem_path),
        theorem_line: raw.theorem_line,
        theorem_name: raw.theorem_name,
        outcome,
        guarantee: raw.guarantee,
        assumptions: raw.assumptions,
        axioms: raw.axioms,
    }
}
