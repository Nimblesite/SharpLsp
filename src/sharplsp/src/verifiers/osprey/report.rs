//! Judges a file's promises by what the compiler refused.
//! Implements [VERIFY-ADAPTERS-OSPREY], [VERIFY-INVARIANTS-SOUNDNESS].

use std::path::Path;

use lspkit_server::verify::adapters::current_file_report;
use lspkit_server::verify::paths::normalize_string;
use lspkit_server::verify::state::aggregate_verdicts;
use lspkit_server::verify::wire::{
    DiagnosticSeverityKind, ObligationKind, SourceLocation, SourceRange, UnknownReason, Verdict,
    VerificationFileReport, VerifyDiagnostic,
};

use super::promises::{Kind, Promise, Source};
use super::{Check, Refusal, SYSTEM, same_file};
use crate::verifiers::{Finding, lines, problem, unknown};

/// What the check established about one promise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// The checker that reads the promise ran on it.
    pub checked: bool,
    /// The compiler refused the code because of this promise.
    pub refuted: bool,
    /// The compiler accepted everything.
    pub passed: bool,
}

/// The verdict on a promise: refused is failed, accepted is proved, and anything the
/// compiler did not check is unknown. Mirrors `VerifierVerdicts.promiseVerdict` in
/// `src/proofs`.
pub const fn promise_verdict(facts: Facts) -> Verdict {
    if facts.refuted {
        Verdict::Failed
    } else if !facts.checked {
        unknown(UnknownReason::Unsupported)
    } else if facts.passed {
        Verdict::Proved
    } else {
        unknown(UnknownReason::MissingEvidence)
    }
}

/// The report on `file`, whose promises are in `source`.
pub fn build(file: &Path, source: &Source, check: &Check) -> VerificationFileReport {
    let path = normalize_string(file);
    let own: Vec<&Refusal> = check
        .refusals
        .iter()
        .filter(|refusal| same_file(&refusal.file, file))
        .collect();
    let promises = source.promises.iter();
    let rows: Vec<_> = promises
        .map(|promise| judge(&path, promise, source, check, &own).into_obligation(SYSTEM))
        .collect();
    let mut verdicts: Vec<Verdict> = rows.iter().map(|row| row.verdict.clone()).collect();
    // `bounded/unknown` means the checker found no bound, not that one is broken.
    if own
        .iter()
        .any(|refusal| !refusal.message.starts_with("bounded/unknown: "))
    {
        verdicts.push(Verdict::Failed);
    }
    let diagnostics = diagnostics(check, &own);
    let verdict = aggregate_verdicts(&verdicts);
    current_file_report(&path, SYSTEM.name(), verdict, 0, rows, diagnostics)
}

/// Judge one promise.
fn judge(
    path: &str,
    promise: &Promise,
    source: &Source,
    check: &Check,
    own: &[&Refusal],
) -> Finding {
    let refusal = match promise.kind {
        Kind::Effects => own
            .iter()
            .copied()
            .find(|found| breaks_effects(found, promise)),
        Kind::Theorem => own
            .iter()
            .copied()
            .find(|found| breaks_theorem(found, promise)),
        Kind::Argument | Kind::Answer => check
            .refusals
            .iter()
            .find(|found| breaks_range(found, promise)),
    };
    let named = source.names_checker_of(promise) && !promise.ignored;
    // A failed check says nothing about which files it would have read.
    let ran = promise.needs.is_none() || check.disciplined || !check.passed;
    let verdict = promise_verdict(Facts {
        checked: named && ran,
        refuted: refusal.is_some(),
        passed: check.passed,
    });
    let reason = match (&verdict, refusal) {
        (Verdict::Proved, _) => None,
        (_, Some(refusal)) => Some(refusal.message.clone()),
        (_, None) if !(named && ran) => Some(unchecked(promise, named)),
        (_, None) => check.refusals.first().map(stopped),
    };
    Finding {
        name: promise.name.clone(),
        kind: match promise.kind {
            Kind::Theorem => ObligationKind::Theorem,
            _ => ObligationKind::Contract,
        },
        verdict,
        file: path.to_owned(),
        range: lines(promise.line, promise.line),
        detail: Some(promise.text.clone()),
        reason,
    }
}

/// Why no checker read `promise`.
fn unchecked(promise: &Promise, named: bool) -> String {
    let needs = promise.needs.unwrap_or_default();
    if promise.ignored {
        "Osprey does not check what a control operation answers.".to_owned()
    } else if named {
        "Osprey checks this only for files its project's `source_roots` include.".to_owned()
    } else {
        format!("Osprey ignores this until the file starts with `// osprey: types={needs}`.")
    }
}

/// What stopped the check before it reached this promise.
fn stopped(refusal: &Refusal) -> String {
    let file = crate::paths::file_name_of(&refusal.file).unwrap_or_default();
    let line = refusal.line.saturating_add(1);
    format!("The check stopped at {file}:{line}: {}", refusal.message)
}

/// The compiler could not show that the function finishes or stays free of effects.
fn breaks_effects(refusal: &Refusal, promise: &Promise) -> bool {
    let said = &refusal.message;
    refusal.line == promise.line
        && quoted(said).any(|name| is_name(name, &promise.name))
        && (said.contains("terminates") || said.contains("declared effects do not include"))
}

/// The proof kernel refused the statement on this line.
fn breaks_theorem(refusal: &Refusal, promise: &Promise) -> bool {
    let code = refusal.message.split(": ").next().unwrap_or_default();
    refusal.line == promise.line && code.ends_with("/kernel")
}

/// Some value the promise covers is out of range: an argument for `@bound` and
/// `@requires`, an answer for `@ensures`.
fn breaks_range(refusal: &Refusal, promise: &Promise) -> bool {
    let Some(said) = refusal.message.strip_prefix("bounded/out-of-range: ") else {
        return false;
    };
    let mut names = quoted(said);
    let (argument, subject) = if said.starts_with("argument") {
        let subject = names.next_back();
        (names.next(), subject)
    } else {
        (None, names.next())
    };
    let bound = promise.text.split_whitespace().nth(1);
    subject.is_some_and(|name| is_name(name, &promise.name))
        && match promise.kind {
            // An effect's argument is shown as the caller wrote it, not by its name.
            Kind::Argument => {
                said.starts_with("argument") && (argument == bound || !promise.is_bound())
            }
            _ => !said.starts_with("argument"),
        }
}

/// The names between backquotes in `text`.
fn quoted(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    let parts: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
    parts.into_iter()
}

/// Whether `qualified` (`p::Percent::scale`, `Till.take`) ends in `name`.
fn is_name(qualified: &str, name: &str) -> bool {
    qualified.rsplit([':', '.']).next() == Some(name)
}

/// The refusals in this file, or the one elsewhere that stopped the check.
fn diagnostics(check: &Check, own: &[&Refusal]) -> Vec<VerifyDiagnostic> {
    let error = |message: String, at: SourceRange, related: Vec<SourceLocation>| {
        problem(SYSTEM, DiagnosticSeverityKind::Error, message, at, related)
    };
    if own.is_empty() {
        let elsewhere = check.refusals.first().map(|first| {
            let place = SourceLocation {
                file_path: normalize_string(&first.file),
                range: at(first),
                label: Some(first.message.clone()),
            };
            error(stopped(first), lines(0, 0), vec![place])
        });
        return elsewhere.into_iter().collect();
    }
    own.iter()
        .map(|refusal| error(refusal.message.clone(), at(refusal), Vec::new()))
        .collect()
}

/// The place of `refusal`.
const fn at(refusal: &Refusal) -> SourceRange {
    SourceRange {
        start_line: refusal.line,
        start_col: refusal.column,
        end_line: refusal.line,
        end_col: refusal.column,
    }
}
