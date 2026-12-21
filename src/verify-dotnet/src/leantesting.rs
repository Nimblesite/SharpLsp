//! `LeanTesting` code-bridge manifest parser and coverage analyzer (F# + C#).
//! Implements [VERIFY-ADAPTERS-LEANTESTING] and [VERIFY-ECOSYSTEM-LEANTESTING].

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Deserialize;

use crate::coverage::{
    BridgeOutcome, DotNetLanguage, EvidenceOrigin, MethodCoverageMetrics, MethodEvidence,
    classify_bridge_status, compute_coverage, default_true,
};
use crate::paths;

/// Top-level `leantesting.json` project configuration.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeanTestingConfig {
    /// Relative or absolute path to `laws-manifest.json`.
    #[serde(default)]
    laws_manifest: Option<String>,
    /// Relative or absolute path to `method_inventory.json`.
    #[serde(default)]
    method_inventory: Option<String>,
    /// Relative or absolute path to `method_coverage_baseline.json`.
    #[serde(default)]
    coverage_baseline: Option<String>,
    /// Relative or absolute path to `conformance_vectors.json`.
    #[serde(default)]
    conformance_vectors: Option<String>,
}

/// `laws-manifest.json` wrapper.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LawsManifestFile {
    /// Declared code-to-proof laws.
    #[serde(default)]
    laws: Vec<RawLawEntry>,
}

/// One law entry in `laws-manifest.json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLawEntry {
    /// Stable law identifier.
    id: String,
    /// Display name (defaults to `id`).
    #[serde(default)]
    name: Option<String>,
    /// Host F# or C# source file path.
    source_file: String,
    /// Line in `source_file`.
    #[serde(default)]
    source_line: u32,
    /// Host method symbol name.
    symbol: String,
    /// Explicit language (`"fsharp"` / `"csharp"`); inferred from path when absent.
    #[serde(default)]
    language: Option<String>,
    /// Lean 4 theorem file path.
    theorem_file: String,
    /// Line of the theorem in `theorem_file`.
    #[serde(default)]
    theorem_line: u32,
    /// Lean theorem identifier.
    theorem_name: String,
    /// Raw proof status (`"proved"`, `"failed"`, `"unknown"`).
    #[serde(default)]
    status: String,
    /// True when anchor or signature drifted (`LT0002`).
    #[serde(default)]
    drifted: bool,
    /// Optional drift diagnostic code (`LT0001`–`LT0004`).
    #[serde(default)]
    drift_code: Option<String>,
    /// Human-readable drift explanation.
    #[serde(default)]
    drift_reason: Option<String>,
    /// True when the verified revision matches current code (defaults to `true`).
    #[serde(default = "default_true")]
    revision_matches: bool,
    /// True when the Lean proof still contains `sorry` or `admit`.
    #[serde(default)]
    has_sorry: bool,
    /// Non-standard axioms referenced by the theorem.
    #[serde(default)]
    axioms: Vec<String>,
}

/// `method_inventory.json` schema.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MethodInventoryFile {
    /// Every compiled .NET method in the coverage denominator.
    #[serde(default)]
    methods: Vec<RawMethodInventoryEntry>,
}

/// One method in `method_inventory.json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMethodInventoryEntry {
    /// Fully qualified method symbol name.
    symbol: String,
    /// Source file containing the method.
    source_file: String,
    /// Start line in `source_file`.
    #[serde(default)]
    line: u32,
}

/// `method_coverage_baseline.json` schema.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoverageBaselineFile {
    /// Minimum acceptable integer coverage percentage (`0..=100`).
    min_coverage_percent: u64,
}

/// `conformance_vectors.json` schema.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConformanceVectorsFile {
    /// Differential test suites linked to laws (`[LeanVectors]` / `[VerifiesLaw]`).
    #[serde(default)]
    suites: Vec<RawConformanceSuite>,
}

/// One differential conformance suite entry.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawConformanceSuite {
    /// Suite or test class/module name.
    name: String,
    /// Law IDs exercised by this differential suite.
    #[serde(default)]
    law_ids: Vec<String>,
    /// Path to the xUnit test file (`.fs` or `.cs`).
    test_file: String,
    /// Number of conformance vectors in the suite.
    #[serde(default)]
    vector_count: usize,
}

/// Analyzed `LeanTesting` code-to-proof law.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyzedLaw {
    /// Stable law ID.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Normalized host F# or C# source path.
    pub source_file: String,
    /// Line in `source_file`.
    pub source_line: u32,
    /// Host symbol name.
    pub symbol: String,
    /// Detected F# or C# language.
    pub language: DotNetLanguage,
    /// Normalized Lean theorem file path.
    pub theorem_file: String,
    /// Line in `theorem_file`.
    pub theorem_line: u32,
    /// Lean theorem name.
    pub theorem_name: String,
    /// Soundness-classified outcome.
    pub outcome: BridgeOutcome,
    /// True when the anchor drifted.
    pub drifted: bool,
    /// True when source revision matches.
    pub revision_matches: bool,
    /// Non-standard axioms.
    pub axioms: Vec<String>,
}

/// One unproved method from `method_inventory.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnprovedMethod {
    /// Fully qualified method symbol name.
    pub symbol: String,
    /// Normalized source file path.
    pub source_file: String,
    /// Source line.
    pub line: u32,
}

/// Conformance test suite link (NEVER counts toward formal proof coverage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceSuiteLink {
    /// Suite name.
    pub name: String,
    /// Linked law IDs.
    pub law_ids: Vec<String>,
    /// Normalized xUnit test file path.
    pub test_file: String,
    /// Number of vectors.
    pub vector_count: usize,
}

/// Complete analyzed `LeanTesting` report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeanTestingReport {
    /// Normalized path to the entry manifest (`leantesting.json` or `laws-manifest.json`).
    pub manifest_path: String,
    /// Analyzed bridged laws.
    pub laws: Vec<AnalyzedLaw>,
    /// Conformance vector suites (strictly separate from formal proof counts).
    pub conformance_suites: Vec<ConformanceSuiteLink>,
    /// Methods in `method_inventory.json` without a current non-drifted proof.
    pub unproved_methods: Vec<UnprovedMethod>,
    /// Soundness-first method coverage metrics.
    pub coverage: MethodCoverageMetrics,
    /// Optional minimum baseline coverage percentage from `method_coverage_baseline.json`.
    pub baseline_min_percent: Option<u64>,
    /// True when `coverage.coverage_percent < baseline_min_percent`.
    pub below_baseline: bool,
}

/// True when `path` is a `LeanTesting` entry manifest (`leantesting.json` or `laws-manifest.json`).
#[must_use]
pub fn is_leantesting_manifest(path: &Path) -> bool {
    paths::has_file_name(path, "leantesting.json")
        || paths::has_file_name(path, "laws-manifest.json")
}

/// Parse and analyze a `LeanTesting` manifest (`leantesting.json` or `laws-manifest.json`).
///
/// # Errors
/// Returns an error if the manifest or referenced JSON files cannot be read or parsed.
pub fn analyze_manifest(manifest_path: &Path) -> Result<LeanTestingReport> {
    let base_dir = paths::parent_dir(manifest_path);
    let config = load_config(manifest_path)?;
    let laws_path = resolve_laws_path(manifest_path, &config, base_dir);
    let raw_laws: LawsManifestFile = paths::read_json(&laws_path)?;
    let laws = raw_laws
        .laws
        .into_iter()
        .map(|entry| analyze_law(entry, base_dir))
        .collect::<Vec<_>>();
    let inventory = load_optional_inventory(&config, base_dir)?;
    let conformance_suites = load_optional_vectors(&config, base_dir)?;
    let baseline_min_percent = load_optional_baseline(&config, base_dir)?;
    Ok(build_report(
        manifest_path,
        laws,
        inventory,
        conformance_suites,
        baseline_min_percent,
    ))
}

/// Load `leantesting.json` when given one, or default config for a direct `laws-manifest.json`.
fn load_config(manifest_path: &Path) -> Result<LeanTestingConfig> {
    if paths::has_file_name(manifest_path, "leantesting.json") {
        paths::read_json(manifest_path)
    } else {
        Ok(LeanTestingConfig::default())
    }
}

/// Resolve `laws-manifest.json` from config or directly from `manifest_path`.
fn resolve_laws_path(
    manifest_path: &Path,
    config: &LeanTestingConfig,
    base_dir: Option<&Path>,
) -> PathBuf {
    if paths::has_file_name(manifest_path, "laws-manifest.json") {
        return manifest_path.to_path_buf();
    }
    let rel = config
        .laws_manifest
        .as_deref()
        .unwrap_or("laws-manifest.json");
    paths::resolve_normalized(rel, base_dir)
}

/// Load optional companion JSON if configured or present beside the manifest.
fn load_optional_companion<T: serde::de::DeserializeOwned>(
    configured: Option<&str>,
    default_name: &str,
    base_dir: Option<&Path>,
) -> Result<Option<T>> {
    let candidate = paths::resolve_normalized(configured.unwrap_or(default_name), base_dir);
    if configured.is_none() && !candidate.is_file() {
        return Ok(None);
    }
    paths::read_json(&candidate).map(Some)
}

/// Load optional `method_inventory.json`.
fn load_optional_inventory(
    config: &LeanTestingConfig,
    base_dir: Option<&Path>,
) -> Result<Vec<UnprovedMethod>> {
    let file: Option<MethodInventoryFile> = load_optional_companion(
        config.method_inventory.as_deref(),
        "method_inventory.json",
        base_dir,
    )?;
    Ok(file.map_or_default(|inv| {
        inv.methods
            .into_iter()
            .map(|m| UnprovedMethod {
                symbol: m.symbol,
                source_file: paths::normalize_string(&paths::resolve_normalized(
                    &m.source_file,
                    base_dir,
                )),
                line: m.line,
            })
            .collect()
    }))
}

/// Load optional `conformance_vectors.json`.
fn load_optional_vectors(
    config: &LeanTestingConfig,
    base_dir: Option<&Path>,
) -> Result<Vec<ConformanceSuiteLink>> {
    let file: Option<ConformanceVectorsFile> = load_optional_companion(
        config.conformance_vectors.as_deref(),
        "conformance_vectors.json",
        base_dir,
    )?;
    Ok(file.map_or_default(|vectors| {
        vectors
            .suites
            .into_iter()
            .map(|s| ConformanceSuiteLink {
                name: s.name,
                law_ids: s.law_ids,
                test_file: paths::normalize_string(&paths::resolve_normalized(
                    &s.test_file,
                    base_dir,
                )),
                vector_count: s.vector_count,
            })
            .collect()
    }))
}

/// Load optional `method_coverage_baseline.json`.
fn load_optional_baseline(
    config: &LeanTestingConfig,
    base_dir: Option<&Path>,
) -> Result<Option<u64>> {
    let file: Option<CoverageBaselineFile> = load_optional_companion(
        config.coverage_baseline.as_deref(),
        "method_coverage_baseline.json",
        base_dir,
    )?;
    Ok(file.map(|baseline| baseline.min_coverage_percent))
}

/// Classify one raw law entry with soundness-first semantics.
fn analyze_law(raw: RawLawEntry, base_dir: Option<&Path>) -> AnalyzedLaw {
    let source_path = paths::resolve_normalized(&raw.source_file, base_dir);
    let theorem_path = paths::resolve_normalized(&raw.theorem_file, base_dir);
    let language = resolve_language(raw.language.as_deref(), &source_path);
    let stale_info = (raw.drifted || !raw.revision_matches).then(|| {
        (
            raw.drift_code.unwrap_or_else(|| "LT0002".to_owned()),
            raw.drift_reason.unwrap_or_else(|| {
                "source anchor or revision drifted from Lean theorem".to_owned()
            }),
        )
    });
    let outcome = classify_bridge_status(&raw.status, raw.has_sorry, &raw.axioms, stale_info);
    AnalyzedLaw {
        name: raw.name.unwrap_or_else(|| raw.id.clone()),
        id: raw.id,
        source_file: paths::normalize_string(&source_path),
        source_line: raw.source_line,
        symbol: raw.symbol,
        language,
        theorem_file: paths::normalize_string(&theorem_path),
        theorem_line: raw.theorem_line,
        theorem_name: raw.theorem_name,
        outcome,
        drifted: raw.drifted,
        revision_matches: raw.revision_matches,
        axioms: raw.axioms,
    }
}

/// Resolve F# or C# language from explicit label or file extension (F# first).
fn resolve_language(explicit: Option<&str>, source_path: &Path) -> DotNetLanguage {
    if let Some(lang) = explicit {
        if lang.eq_ignore_ascii_case("fsharp") || lang.eq_ignore_ascii_case("f#") {
            return DotNetLanguage::FSharp;
        }
        if lang.eq_ignore_ascii_case("csharp") || lang.eq_ignore_ascii_case("c#") {
            return DotNetLanguage::CSharp;
        }
    }
    paths::dotnet_language_of(source_path).unwrap_or(DotNetLanguage::FSharp)
}

/// Assemble the final `LeanTestingReport` obeying `src/proofs/VerificationState.lean`.
fn build_report(
    manifest_path: &Path,
    laws: Vec<AnalyzedLaw>,
    inventory: Vec<UnprovedMethod>,
    conformance_suites: Vec<ConformanceSuiteLink>,
    baseline_min_percent: Option<u64>,
) -> LeanTestingReport {
    let mut evidence: Vec<MethodEvidence> = laws.iter().map(law_to_evidence).collect();
    for _suite in &conformance_suites {
        evidence.push(MethodEvidence {
            proved: true,
            current: true,
            origin: EvidenceOrigin::GeneratedTest,
        });
    }
    let proved_symbols: std::collections::HashSet<&str> = laws
        .iter()
        .filter(|law| law.outcome == BridgeOutcome::Proved)
        .map(|law| law.symbol.as_str())
        .collect();
    let total_methods = inventory.len().max(laws.len());
    let coverage = compute_coverage(&evidence, total_methods);
    let unproved_methods = inventory
        .into_iter()
        .filter(|m| !proved_symbols.contains(m.symbol.as_str()))
        .collect();
    let below_baseline =
        baseline_min_percent.is_some_and(|min_pct| coverage.coverage_percent < min_pct);
    LeanTestingReport {
        manifest_path: paths::normalize_string(manifest_path),
        laws,
        conformance_suites,
        unproved_methods,
        coverage,
        baseline_min_percent,
        below_baseline,
    }
}

/// Convert one analyzed law to `MethodEvidence` for proved coverage math.
const fn law_to_evidence(law: &AnalyzedLaw) -> MethodEvidence {
    MethodEvidence {
        proved: matches!(law.outcome, BridgeOutcome::Proved),
        current: law.revision_matches,
        origin: EvidenceOrigin::BridgedMethod {
            drifted: law.drifted,
            revision_matches: law.revision_matches,
        },
    }
}
