//! Every way a promise is judged, with the refusals `osprey 0.51.2` prints.
//! Tests [VERIFY-ADAPTERS-OSPREY], [VERIFY-INVARIANTS-SOUNDNESS].

use std::path::PathBuf;

use super::*;

const FILE: &str = "/p/src/a.ospml";

/// One row of the proved table.
#[derive(serde::Deserialize)]
struct ProvedRow {
    /// Its checker ran, the compiler refused it, everything was accepted.
    #[serde(flatten)]
    facts: ProvedFacts,
    /// What the promise may claim.
    verdict: Verdict,
    /// It gets a warning of its own.
    warned: bool,
}

/// The facts of one row.
#[derive(serde::Deserialize)]
struct ProvedFacts {
    /// Its checker ran.
    checked: bool,
    /// The compiler refused it.
    refuted: bool,
    /// Everything was accepted.
    passed: bool,
}

/// The proved table.
#[derive(serde::Deserialize)]
struct Proved {
    /// Every combination of facts.
    promises: Vec<ProvedRow>,
}

/// The shipped functions are the ones `VerifierVerdicts.lean` proves sound: green only when
/// checked, and never silent when not (osprey#781).
#[test]
fn a_promise_is_proved_only_when_it_was_checked_and_never_ignored_in_silence() {
    let table: Proved = serde_json::from_str(crate::verifiers::PROVED_TABLES).expect("a table");
    assert_eq!(table.promises.len(), 8, "every combination of facts");
    for row in table.promises {
        let facts = Facts {
            checked: row.facts.checked,
            refuted: row.facts.refuted,
            passed: row.facts.passed,
        };
        assert_eq!(promise_verdict(facts), row.verdict, "{facts:?}");
        let source = Source {
            discipline: Some("bounded".to_owned()),
            promises: vec![promise(
                "scale",
                "@bound p in 0..100",
                Kind::Argument,
                Some("bounded"),
            )],
        };
        let refuted =
            "bounded/out-of-range: argument `p` to `scale` is in [150, 150], outside [0, 100]";
        let refusals = match (row.facts.refuted, row.facts.passed) {
            (true, false) => vec![refusal(FILE, refuted)],
            (false, false) => vec![refusal("/p/src/b.ospml", "Osprey cannot read the code.")],
            (false, true) => Vec::new(),
            // The compiler never refuses what it accepts.
            (true, true) => continue,
        };
        // A check that fails has read the promise; only an accepted one can have skipped it.
        if !row.facts.passed && !row.facts.checked {
            continue;
        }
        let check = Check {
            passed: row.facts.passed,
            disciplined: row.facts.checked,
            refusals,
        };
        let report = build(Path::new(FILE), &source, &check);
        let verdicts: Vec<_> = report.obligations.iter().map(|row| &row.verdict).collect();
        assert_eq!(verdicts, [&row.verdict], "{facts:?}");
        let warning = DiagnosticSeverityKind::Warning;
        let warned = report
            .diagnostics
            .iter()
            .any(|found| found.severity == warning);
        assert_eq!(warned, row.warned, "{facts:?}: {:?}", report.diagnostics);
    }
}

/// A promise on zero-based line 3.
fn promise(name: &str, text: &str, kind: Kind, needs: Option<&'static str>) -> Promise {
    Promise {
        name: name.to_owned(),
        line: 3,
        text: text.to_owned(),
        kind,
        needs,
        ignored: None,
    }
}

/// A refusal on zero-based line 3 of `file`.
fn refusal(file: &str, message: &str) -> Refusal {
    Refusal {
        file: PathBuf::from(file),
        line: 3,
        column: 4,
        message: message.to_owned(),
    }
}

/// The verdict on `promise`, and on its file, after `refusals`.
fn judged(
    promise: Promise,
    discipline: Option<&str>,
    refusals: Vec<Refusal>,
    disciplined: bool,
) -> (Verdict, Verdict, usize) {
    let source = Source {
        discipline: discipline.map(str::to_owned),
        promises: vec![promise],
    };
    let check = Check {
        passed: refusals.is_empty(),
        disciplined,
        refusals,
    };
    let report = build(Path::new(FILE), &source, &check);
    let row = report.obligations.first().map_or(Verdict::Failed, |row| {
        assert_eq!(
            row.reason.is_none(),
            row.verdict == Verdict::Proved,
            "{row:?}"
        );
        row.verdict.clone()
    });
    (row, report.verdict, report.diagnostics.len())
}

/// Each refusal, the promise it is judged against, and the verdict on that promise.
fn refusals() -> Vec<(Promise, &'static str, Verdict)> {
    let bound = || {
        promise(
            "scale",
            "@bound p in 0..100",
            Kind::Argument,
            Some("bounded"),
        )
    };
    let requires = || {
        promise(
            "take",
            "@requires amount in 0..5",
            Kind::Argument,
            Some("bounded"),
        )
    };
    let ensures = || {
        promise(
            "withdraw",
            "@ensures result in 0..100",
            Kind::Answer,
            Some("bounded"),
        )
    };
    let clean = || promise("spin", "Always finishes.", Kind::Effects, None);
    let theorem = || promise("t", "theorem t : p := x", Kind::Theorem, Some("dependent"));
    let missing = unknown(UnknownReason::MissingEvidence);
    vec![
        (
            bound(),
            "bounded/out-of-range: argument `p` to `n::Percent::scale` is in [150, 150], outside [0, 100]",
            Verdict::Failed,
        ),
        (
            bound(),
            "bounded/out-of-range: argument `q` to `scale` is in [150, 150], outside [0, 100]",
            missing.clone(),
        ),
        (
            bound(),
            "bounded/out-of-range: argument `p` to `rescale` is in [150, 150], outside [0, 100]",
            missing.clone(),
        ),
        (
            bound(),
            "bounded/unknown: argument `total` to `scale` has no bound",
            missing.clone(),
        ),
        (
            requires(),
            "bounded/out-of-range: argument `amount + 51` to `Till.take` is in [51, 101], outside [0, 100]",
            Verdict::Failed,
        ),
        (
            ensures(),
            "bounded/out-of-range: the answer of `Ledger.withdraw` is in [250, 250], outside [0, 100]",
            Verdict::Failed,
        ),
        (
            ensures(),
            "bounded/out-of-range: the value `Ledger.withdraw` is resumed with is in [250, 250], outside [0, 100]",
            Verdict::Failed,
        ),
        (
            ensures(),
            "bounded/out-of-range: argument `x` to `withdraw` is in [250, 250], outside [0, 100]",
            missing.clone(),
        ),
        (
            clean(),
            "Osprey cannot prove that `p::spin` terminates. Add `div` to its declared effects or use terminating calls.",
            Verdict::Failed,
        ),
        (
            clean(),
            "The function `spin` calls `print`, which its declared effects do not include. Remove its effect annotation.",
            Verdict::Failed,
        ),
        (
            clean(),
            "In the body of `spin`, the types `int` and `float` do not match.",
            missing.clone(),
        ),
        (
            clean(),
            "Osprey cannot prove that `spinner` terminates.",
            missing.clone(),
        ),
        (
            theorem(),
            "dependent/kernel: type mismatch: `a` has type `Admin` but `Editor` was expected",
            Verdict::Failed,
        ),
        (
            theorem(),
            "dependent/syntax: unexpected `)`",
            missing.clone(),
        ),
    ]
}

#[test]
fn each_refusal_breaks_the_promise_it_is_about_and_no_other() {
    for (promise, message, expected) in refusals() {
        let discipline = promise.needs;
        let (row, file, problems) =
            judged(promise, discipline, vec![refusal(FILE, message)], false);
        assert_eq!(row, expected, "{message}");
        let unbounded = message.starts_with("bounded/unknown");
        assert_eq!(file == Verdict::Failed, !unbounded, "{message}");
        assert_eq!(problems, 1);
    }
}

/// osprey 0.51.2 accepts `try (resume 999) ?: 0` against `@ensures result in 0..10`, and the
/// program answers 999 (osprey#851): its `ok` proves nothing, its refusal still disproves.
#[test]
fn a_control_operations_answer_is_never_proved_and_can_be_disproved() {
    let promise = Promise {
        ignored: Some(Ignored::Control),
        ..promise(
            "turn",
            "@ensures result in 0..10",
            Kind::Answer,
            Some("bounded"),
        )
    };
    let accepted = judged(promise.clone(), Some("bounded"), Vec::new(), true);
    let unsupported = unknown(UnknownReason::Unsupported);
    assert_eq!(accepted, (unsupported.clone(), unsupported, 1));
    let resumed = "bounded/out-of-range: the value `Dial.turn` is resumed with is in [999, 999], outside [0, 10]";
    let refused = judged(
        promise,
        Some("bounded"),
        vec![refusal(FILE, resumed)],
        false,
    );
    assert_eq!(refused, (Verdict::Failed, Verdict::Failed, 1));
}

#[test]
fn a_promise_nobody_read_is_unknown_even_when_everything_passed() {
    let bound = || {
        promise(
            "scale",
            "@bound p in 0..100",
            Kind::Argument,
            Some("bounded"),
        )
    };
    let unsupported = unknown(UnknownReason::Unsupported);
    for (discipline, disciplined, expected) in [
        (Some("bounded"), true, Verdict::Proved),
        (Some("bounded"), false, unsupported.clone()),
        (Some("dependent"), true, unsupported.clone()),
        (None, true, unsupported.clone()),
    ] {
        let (row, file, warnings) = judged(bound(), discipline, Vec::new(), disciplined);
        assert_eq!(
            (&row, &file),
            (&expected, &expected),
            "{discipline:?} {disciplined}"
        );
        assert_eq!(
            warnings,
            usize::from(row != Verdict::Proved),
            "never in silence"
        );
    }
    for ignored in [
        Ignored::Control,
        Ignored::Homeless,
        Ignored::Comment,
        Ignored::Misspelt("@bound"),
    ] {
        let promise = Promise {
            ignored: Some(ignored),
            ..bound()
        };
        let (row, file, warnings) = judged(promise, Some("bounded"), Vec::new(), true);
        assert_eq!(
            (row, file, warnings),
            (unsupported.clone(), unsupported.clone(), 1)
        );
    }
    let clean = promise("f", "Always finishes.", Kind::Effects, None);
    assert_eq!(judged(clean, None, Vec::new(), false).0, Verdict::Proved);
}

/// What the compiler says when nothing reads the file: nothing is disproved, nothing is
/// proved, and both the header and the promise say so (osprey#781, osprey#839).
#[test]
fn a_file_no_checker_reads_is_unknown_and_loud_in_every_osprey_version() {
    let unsupported = unknown(UnknownReason::Unsupported);
    let lone = "Nothing checks the `bounded` guarantees in this file, because it is not part of a project. Add an `osprey.toml` that lists the package providing `bounded` under [dependencies], and check the project.";
    let nameless = "The `types=` header names no type discipline. Write a name after it, such as `types=bounded`, or remove the header.";
    let missing = "discipline-error: no dependency registers the type discipline `bounded`; add the package that declares `[discipline] name = \"bounded\"` under [dependencies]";
    for (refusals, problems) in [
        (vec![refusal(FILE, lone)], 2),
        (vec![refusal(FILE, missing)], 2),
        (vec![refusal(FILE, nameless)], 2),
        // A lone file in 0.51.1.
        (Vec::new(), 1),
    ] {
        let bound = promise(
            "scale",
            "@bound p in 0..100",
            Kind::Argument,
            Some("bounded"),
        );
        let judged = judged(bound, Some("bounded"), refusals, false);
        assert_eq!(judged, (unsupported.clone(), unsupported.clone(), problems));
    }
    let clean = promise("f", "Always finishes.", Kind::Effects, None);
    let (row, file, _) = judged(clean, Some("bounded"), vec![refusal(FILE, lone)], false);
    let missing = unknown(UnknownReason::MissingEvidence);
    assert_eq!(
        (&row, &file),
        (&missing, &missing),
        "Osprey stopped before it looked"
    );
}

#[test]
fn a_refusal_elsewhere_leaves_this_file_unknown_and_says_where() {
    let clean = promise("f", "Always finishes.", Kind::Effects, None);
    let elsewhere = refusal("/p/src/b.ospml", "Osprey cannot read the code near `->`.");
    let (row, file, problems) = judged(clean, None, vec![elsewhere], false);
    let missing = unknown(UnknownReason::MissingEvidence);
    assert_eq!((row, file, problems), (missing.clone(), missing.clone(), 1));
    let nothing = Check {
        passed: true,
        disciplined: true,
        refusals: Vec::new(),
    };
    let report = build(Path::new(FILE), &Source::default(), &nothing);
    assert_eq!(
        report.verdict, missing,
        "a file that promises nothing proves nothing"
    );
}
