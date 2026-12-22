//! Judges a file's promises by what the compiler refused.
//! Implements [VERIFY-ADAPTERS-OSPREY], [VERIFY-INVARIANTS-SOUNDNESS].

use std::path::Path;

use lspkit_server::verify::adapters::current_file_report;
use lspkit_server::verify::paths::normalize_string;
use lspkit_server::verify::state::aggregate_verdicts;
use lspkit_server::verify::wire::{
    DiagnosticSeverityKind, ObligationKind, SourceLocation, SourceRange, UnknownReason, Verdict,
    VerificationFileReport, VerificationObligation, VerifyDiagnostic,
};

use super::promises::{Ignored, Kind, Promise, Source};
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
    if own.iter().any(|refusal| disproves(refusal)) {
        verdicts.push(Verdict::Failed);
    }
    let mut diagnostics = diagnostics(check, &own);
    diagnostics.extend(rows.iter().filter_map(ignored_promise));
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
    let named = source.names_checker_of(promise) && promise.ignored.is_none();
    // A failed check says nothing about which files it would have read, unless it failed
    // because nothing reads this one.
    let unread = own.iter().any(|refusal| finds_no_checker(refusal));
    let ran = promise.needs.is_none() || check.disciplined || !(check.passed || unread);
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

/// Why no checker read `promise`, and what makes one read it.
fn unchecked(promise: &Promise, named: bool) -> String {
    let needs = promise.needs.unwrap_or_default();
    match promise.ignored {
        Some(Ignored::Control) => {
            "Not proved: Osprey's check can miss a `resume` that answers with something else."
                .to_owned()
        }
        Some(Ignored::Homeless) => "Nothing checks this: no function stands below it.".to_owned(),
        Some(Ignored::Comment) => {
            "Nothing checks this: Osprey reads a promise only from a comment that starts with exactly two slashes, `// @`.".to_owned()
        }
        Some(Ignored::Misspelt(meant)) => {
            let word = promise.text.split_whitespace().next().unwrap_or_default();
            format!("Nothing checks this: `{word}` means nothing to Osprey. Write `{meant}`.")
        }
        None if named => format!(
            "Nothing checks this: Osprey reads it only in a project whose `osprey.toml` depends on `@osprey/{needs}` and whose `source_roots` include this file."
        ),
        None => format!(
            "Nothing checks this for certain: every Osprey version reads it only when the file starts with exactly `// osprey: types={needs}`."
        ),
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

/// The warning on a promise nothing checked: it reads as guaranteed and is not, so it is
/// never left to a grey icon ([osprey#781](https://github.com/Nimblesite/osprey/issues/781)).
fn ignored_promise(row: &VerificationObligation) -> Option<VerifyDiagnostic> {
    let ignored = row.verdict == unknown(UnknownReason::Unsupported);
    let reason = row.reason.clone().filter(|_| ignored)?;
    let warning = DiagnosticSeverityKind::Warning;
    Some(problem(
        SYSTEM,
        warning,
        reason,
        row.range.clone(),
        Vec::new(),
    ))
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

/// Whether `refusal` shows the file to be wrong, rather than that nothing could tell:
/// `bounded/unknown` means the checker found no bound, not that one is broken.
fn disproves(refusal: &Refusal) -> bool {
    !refusal.message.starts_with("bounded/unknown: ") && !finds_no_checker(refusal)
}

/// Osprey 0.51.2 and later refuse a file whose discipline nothing provides
/// ([osprey#781](https://github.com/Nimblesite/osprey/issues/781)); earlier ones say `ok`.
fn finds_no_checker(refusal: &Refusal) -> bool {
    [
        "Nothing checks the `",
        "The `types=` header names no type discipline",
        "discipline-error: ",
    ]
    .iter()
    .any(|start| refusal.message.starts_with(start))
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

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
