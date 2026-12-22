//! Turns what `leantesting` and Lean said into the rows every editor shows.
//! Implements [VERIFY-ADAPTERS-LEANTESTING], [VERIFY-INVARIANTS-SOUNDNESS].

use std::collections::BTreeSet;
use std::path::Path;

use lspkit_server::verify::adapters::current_file_report;
use lspkit_server::verify::paths::normalize_string;
use lspkit_server::verify::state::aggregate_verdicts;
use lspkit_server::verify::wire::{
    CodeBridgeLink, DiagnosticSeverityKind, ObligationKind, ProofCoverageSummary, SourceLocation,
    SourceRange, TargetLanguage, UnknownReason, Verdict, VerificationFileReport,
    VerificationObligation, VerifyDiagnostic,
};

use super::SYSTEM;
use super::kernel::Proof;
use super::project::{Law, Method, Project, theorem_line};
use super::tool::Checks;
use crate::document_kind::Engine;
use crate::paths;
use crate::verifiers::{Finding, count, lines, problem, unknown, zero_based};

/// Where the settings file's own diagnostics go.
const TOP: SourceRange = lines(0, 0);

/// How a law stands to the .NET source it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// It names no source: a proof about a model.
    None,
    /// A contract on that source no longer holds.
    Broken,
    /// The source changed since it was reviewed, was never reviewed, or is gone.
    Drifted,
    /// Neither the inventory nor a contract ties the source to the law.
    Unchecked,
    /// The source is what the author reviewed.
    Current,
}

/// The verdict on a law: Lean's own, unless the code it speaks about is not shown to be
/// the code that is there. Mirrors `VerifierVerdicts.lawVerdict` in `src/proofs`.
pub const fn law_verdict(kernel: &Verdict, link: Link) -> Verdict {
    match (link, kernel) {
        (Link::Broken, _) | (_, Verdict::Failed) => Verdict::Failed,
        (Link::Drifted | Link::Unchecked, Verdict::Proved) => {
            unknown(UnknownReason::MissingEvidence)
        }
        (_, Verdict::Proved) => Verdict::Proved,
        (_, Verdict::Unknown { reason }) => unknown(copy_reason(reason)),
    }
}

/// `reason` again; the wire type is `Clone` but not `Copy`.
const fn copy_reason(reason: &UnknownReason) -> UnknownReason {
    match reason {
        UnknownReason::MissingEvidence => UnknownReason::MissingEvidence,
        UnknownReason::Hole => UnknownReason::Hole,
        UnknownReason::AxiomDependency => UnknownReason::AxiomDependency,
        UnknownReason::OutOfFuel => UnknownReason::OutOfFuel,
        UnknownReason::Timeout => UnknownReason::Timeout,
        UnknownReason::Unsupported => UnknownReason::Unsupported,
        UnknownReason::ToolError => UnknownReason::ToolError,
    }
}

/// The report on the project `settings` marks. `proofs` holds one answer per law.
pub fn build(
    settings: &Path,
    project: &Project,
    checks: &Checks,
    proofs: &[Proof],
) -> VerificationFileReport {
    let laws = project.laws.iter().zip(proofs);
    let laws: Vec<_> = laws
        .map(|(law, proof)| law_row(project, checks, law, proof))
        .collect();
    let coverage = coverage(project, checks, &laws);
    let diagnostics = diagnostics(project, checks);
    let mut verdicts: Vec<Verdict> = laws.iter().map(|row| row.verdict.clone()).collect();
    if !checks.violations.is_empty() {
        verdicts.push(Verdict::Failed);
    }
    let mut report = current_file_report(
        &normalize_string(settings),
        SYSTEM.name(),
        aggregate_verdicts(&verdicts),
        0,
        laws,
        diagnostics,
    );
    report.coverage = coverage;
    report
}

/// Whether two of the project's files name one source: the tool prints them as the system
/// it runs on spells them, and people write them as they please.
fn same_source(left: &str, right: &str) -> bool {
    paths::native_paths_equal(&paths::slashed(left), &paths::slashed(right))
}

/// The methods of `source`, when it was reviewed.
fn reviewed_methods<'a>(project: &'a Project, source: &str) -> Option<&'a Vec<Method>> {
    let mut files = project.inventory.iter();
    files.find_map(|(file, methods)| same_source(file, source).then_some(methods))
}

/// The source file `law` names, unless it is only a model.
fn source_of(law: &Law) -> Option<&str> {
    Some(law.source_file.trim()).filter(|file| !file.is_empty())
}

/// How `law` stands to its source, and what to tell the user when it does not match.
fn link_of(project: &Project, checks: &Checks, law: &Law) -> (Link, Option<String>) {
    let Some(source) = source_of(law) else {
        return (Link::None, None);
    };
    let mut contracts = project
        .contracts
        .iter()
        .filter(|found| found.law == law.theorem);
    let broken = contracts
        .clone()
        .find_map(|own| checks.violations.iter().find(|(id, _)| *id == own.id));
    if let Some((_, message)) = broken {
        return (Link::Broken, Some(message.clone()));
    }
    if !project.path(source).is_file() {
        return (Link::Drifted, Some(format!("{source} no longer exists.")));
    }
    if checks.stale.iter().any(|stale| same_source(stale, source)) {
        let why = format!("{source} changed since this proof was reviewed.");
        return (Link::Drifted, Some(why));
    }
    if reviewed_methods(project, source).is_some()
        || contracts.any(|found| same_source(&found.file, source))
    {
        return (Link::Current, None);
    }
    let why = format!("Nothing checks that {source} still matches this proof.");
    (Link::Unchecked, Some(why))
}

/// One law, declared in its Lean file and linked to the method it speaks about.
fn law_row(project: &Project, checks: &Checks, law: &Law, proof: &Proof) -> VerificationObligation {
    let (link, drift) = link_of(project, checks, law);
    let lean = project.path(&law.lean_file);
    let declared = theorem_line(&lean, &law.theorem).map_or(0, i64::from);
    let verdict = law_verdict(&proof.verdict, link);
    let finding = Finding {
        name: law.theorem.clone(),
        kind: ObligationKind::Theorem,
        file: normalize_string(&lean),
        range: lines(declared, declared),
        detail: Some(law.summary.clone()).filter(|text| !text.is_empty()),
        reason: match verdict {
            Verdict::Proved => None,
            _ => proof.reason.clone().or_else(|| drift.clone()),
        },
        verdict,
    };
    let mut row = finding.into_obligation(SYSTEM);
    row.axioms.clone_from(&proof.axioms);
    row.has_hole = matches!(
        proof.verdict,
        Verdict::Unknown {
            reason: UnknownReason::Hole
        }
    );
    row.bridge = source_of(law).map(|source| CodeBridgeLink {
        source_file: normalize_string(&project.path(source)),
        source_range: source_range(&law.source_lines),
        symbol_name: symbol_name(project, law, source),
        source_language: language_of(source),
        proof_file: row.file_path.clone(),
        proof_range: row.range.clone(),
        theorem_name: law.theorem.clone(),
        drifted: matches!(link, Link::Broken | Link::Drifted),
        drift_reason: drift,
        revision_matches: link == Link::Current,
    });
    row
}

/// The one-based inclusive lines of `L7-L21` or `L7`.
fn span(source_lines: &str) -> Option<(i64, i64)> {
    let mut bounds = source_lines.split('-').map(|bound| {
        bound
            .trim()
            .trim_start_matches(['L', 'l'])
            .parse::<i64>()
            .ok()
    });
    let start = bounds.next()??;
    let end = bounds.next().flatten().unwrap_or(start);
    (start > 0 && end >= start).then_some((start, end))
}

/// The zero-based range of `L7-L21`; the top of the file when it cannot be read.
fn source_range(source_lines: &str) -> SourceRange {
    span(source_lines).map_or(TOP, |(start, end)| {
        lines(zero_based(start), zero_based(end))
    })
}

/// The reviewed method that shares most lines with `law`, or the file and lines it names.
fn symbol_name(project: &Project, law: &Law, source: &str) -> String {
    let shared = |method: &Method| {
        let (start, end) = span(&law.source_lines)?;
        let overlap = end.min(method.end).saturating_sub(start.max(method.start));
        (overlap >= 0).then_some(overlap)
    };
    let methods = reviewed_methods(project, source).into_iter().flatten();
    let best = methods
        .filter_map(|method| shared(method).map(|lines| (lines, method)))
        .max_by_key(|(lines, _)| *lines);
    best.map_or_else(
        || {
            format!("{source} {}", law.source_lines)
                .trim_end()
                .to_owned()
        },
        |(_, method)| method.name.clone(),
    )
}

/// The language `source` is written in.
fn language_of(source: &str) -> TargetLanguage {
    match Engine::of_language(Path::new(source)) {
        Some(Engine::FSharp) => TargetLanguage::FSharp,
        Some(_) => TargetLanguage::CSharp,
        None => TargetLanguage::Proof,
    }
}

/// The branching methods no law speaks about.
fn uncovered(project: &Project, checks: &Checks) -> Vec<SourceLocation> {
    let files = checks.coverage.files.iter();
    let place = |source: &str, method: &Method| {
        let range = lines(zero_based(method.start), zero_based(method.end));
        location(
            normalize_string(&project.path(source)),
            range,
            Some(method.name.clone()),
        )
    };
    files
        .flat_map(|(source, file)| {
            file.uncovered
                .iter()
                .map(move |method| place(source, method))
        })
        .collect()
}

/// How many of the branching methods the tool counted are proved. The tool counts C#
/// only, so a project without C# has no figure rather than an empty one.
fn coverage(
    project: &Project,
    checks: &Checks,
    laws: &[VerificationObligation],
) -> Option<ProofCoverageSummary> {
    let total = checks.coverage.methods;
    if total <= 0 {
        return None;
    }
    let bridges = || {
        laws.iter()
            .filter_map(|row| Some((row, row.bridge.as_ref()?)))
    };
    let proved: BTreeSet<_> = bridges()
        .filter(|(row, _)| row.verdict == Verdict::Proved)
        .map(|(_, bridge)| (&bridge.source_file, &bridge.symbol_name))
        .collect();
    let proved = count(proved.len()).min(checks.coverage.covered).min(total);
    Some(ProofCoverageSummary {
        verifier_id: SYSTEM.name().to_owned(),
        total_methods: total,
        proved_methods: proved,
        drifted_links: count(bridges().filter(|(_, bridge)| bridge.drifted).count()),
        coverage_percent: proved.saturating_mul(100).checked_div(total)?,
        unproved_symbols: uncovered(project, checks),
    })
}

/// A place in a source file.
const fn location(file_path: String, range: SourceRange, label: Option<String>) -> SourceLocation {
    SourceLocation {
        file_path,
        range,
        label,
    }
}

/// What the settings file must say about the whole project, each pointing at the source
/// that caused it.
fn diagnostics(project: &Project, checks: &Checks) -> Vec<VerifyDiagnostic> {
    let at = |source: &str| {
        let path = project.path(source);
        let exists = path.is_file();
        let found = exists.then(|| location(normalize_string(&path), TOP, Some(source.to_owned())));
        found.into_iter().collect::<Vec<_>>()
    };
    let broken = checks.violations.iter().map(|(id, message)| {
        let contract = project.contracts.iter().find(|own| own.id == *id);
        let related = contract.map_or_else(Vec::new, |own| at(&own.file));
        let message = format!("{id}: {message}");
        problem(SYSTEM, DiagnosticSeverityKind::Error, message, TOP, related)
    });
    let stale = checks.stale.iter().map(|source| {
        let message = format!(
            "{source} changed since its proofs were reviewed. Review them, then run `leantesting inventory`."
        );
        problem(SYSTEM, DiagnosticSeverityKind::Warning, message, TOP, at(source))
    });
    broken.chain(stale).collect()
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
