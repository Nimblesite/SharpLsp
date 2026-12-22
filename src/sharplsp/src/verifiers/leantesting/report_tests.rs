//! Every way Lean's word and the link to the code combine.
//! Tests [VERIFY-ADAPTERS-LEANTESTING], [VERIFY-INVARIANTS-SOUNDNESS].

use anyhow::Context as _;

use super::*;
use crate::verifiers::leantesting::project::Contract;
use crate::verifiers::leantesting::tool::{Coverage, FileCoverage};

/// One row of the proved table.
#[derive(serde::Deserialize)]
struct ProvedRow {
    /// The link, by name.
    link: String,
    /// Lean's word.
    kernel: Verdict,
    /// What the law may claim.
    verdict: Verdict,
}

/// The proved table.
#[derive(serde::Deserialize)]
struct Proved {
    /// Every link with every verdict.
    laws: Vec<ProvedRow>,
}

/// The shipped function is the one `VerifierVerdicts.lean` proves sound, row by row.
#[test]
fn a_law_is_proved_only_when_lean_and_the_code_agree() -> anyhow::Result<()> {
    let table: Proved = serde_json::from_str(crate::verifiers::PROVED_TABLES)?;
    let links = [
        Link::None,
        Link::Broken,
        Link::Drifted,
        Link::Unchecked,
        Link::Current,
    ];
    anyhow::ensure!(
        table.laws.len() == links.len() * 9,
        "every link with every verdict"
    );
    for row in table.laws {
        let named = links.iter().find(|link| format!("{link:?}") == row.link);
        let link = *named.with_context(|| format!("no such link: {}", row.link))?;
        let shipped = law_verdict(&row.kernel, link);
        anyhow::ensure!(
            shipped == row.verdict,
            "{link:?} {:?}: {shipped:?}",
            row.kernel
        );
    }
    Ok(())
}

/// A project with one law on `source`, whose lines are `L3-L5`.
fn project(root: &Path, source: &str) -> anyhow::Result<Project> {
    if !source.is_empty() {
        std::fs::write(root.join(source), "1\n2\n3\n4\n5\n")?;
    }
    std::fs::write(
        root.join("Laws.lean"),
        "-- theorem t\ntheorem t : True := trivial\n",
    )?;
    Ok(Project {
        root: root.to_path_buf(),
        lean_directory: root.to_path_buf(),
        laws: vec![Law {
            theorem: "N.t".to_owned(),
            lean_module: "Laws".to_owned(),
            lean_file: "Laws.lean".to_owned(),
            source_file: source.to_owned(),
            source_lines: "L3-L5".to_owned(),
            summary: "Holds.".to_owned(),
        }],
        contracts: Vec::new(),
        inventory: std::collections::BTreeMap::new(),
        reviewed: false,
    })
}

/// Lean accepted the law.
fn proved() -> [Proof; 1] {
    [Proof {
        verdict: Verdict::Proved,
        reason: None,
        axioms: Vec::new(),
    }]
}

/// The one row of the report, and the report's own verdict.
fn row(project: &Project, checks: &Checks) -> anyhow::Result<(VerificationObligation, Verdict)> {
    let settings = project.root.join("leantesting.json");
    let mut report = build(&settings, project, checks, &proved());
    anyhow::ensure!(report.obligations.len() == 1, "{report:?}");
    Ok((report.obligations.remove(0), report.verdict))
}

#[test]
fn each_kind_of_evidence_decides_for_fsharp_and_csharp_alike() -> anyhow::Result<()> {
    for (source, language) in [
        ("Größe.fs", TargetLanguage::FSharp),
        ("Größe.cs", TargetLanguage::CSharp),
    ] {
        let root = tempfile::tempdir()?;
        let mut project = project(root.path(), source)?;
        let clean = Checks::default();
        let (found, _) = row(&project, &clean)?;
        anyhow::ensure!(
            found.verdict == unknown(UnknownReason::MissingEvidence) && found.reason.is_some()
        );

        project.contracts = vec![Contract {
            id: "c".to_owned(),
            file: source.to_owned(),
            law: "N.t".to_owned(),
        }];
        let (found, overall) = row(&project, &clean)?;
        anyhow::ensure!(
            found.verdict == Verdict::Proved && overall == Verdict::Proved,
            "{found:?}"
        );
        anyhow::ensure!(
            found.reason.is_none() && found.range == lines(1, 1),
            "{found:?}"
        );
        let link = found.bridge.context("linked")?;
        anyhow::ensure!(
            link.source_language == language && link.source_range == lines(2, 4),
            "{link:?}"
        );
        anyhow::ensure!(link.symbol_name == format!("{source} L3-L5") && link.revision_matches);

        let stale = Checks {
            stale: vec![source.to_owned()],
            ..Checks::default()
        };
        let (found, _) = row(&project, &stale)?;
        anyhow::ensure!(
            found.verdict == unknown(UnknownReason::MissingEvidence),
            "{found:?}"
        );
        anyhow::ensure!(
            found
                .bridge
                .is_some_and(|link| link.drifted && !link.revision_matches)
        );

        let broken = Checks {
            violations: vec![("c".to_owned(), "gone".to_owned())],
            ..Checks::default()
        };
        let (found, overall) = row(&project, &broken)?;
        anyhow::ensure!(found.verdict == Verdict::Failed && overall == Verdict::Failed);
        anyhow::ensure!(found.reason.as_deref() == Some("gone"), "{found:?}");

        std::fs::remove_file(root.path().join(source))?;
        let (found, _) = row(&project, &clean)?;
        anyhow::ensure!(
            found.verdict != Verdict::Proved,
            "its code is gone: {found:?}"
        );
    }
    Ok(())
}

#[test]
fn a_violated_contract_no_law_relies_on_still_fails_the_project() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let project = project(root.path(), "")?;
    let broken = Checks {
        violations: vec![("orphan".to_owned(), "gone".to_owned())],
        ..Checks::default()
    };
    let settings = project.root.join("leantesting.json");
    let report = build(&settings, &project, &broken, &proved());
    let [law, contract] = report.obligations.as_slice() else {
        anyhow::bail!("the law and the violation: {report:?}");
    };
    anyhow::ensure!(
        law.verdict == Verdict::Proved && law.bridge.is_none(),
        "a model: {law:?}"
    );
    anyhow::ensure!(contract.verdict == Verdict::Failed, "{contract:?}");
    anyhow::ensure!(contract.reason.as_deref() == Some("orphan: gone"));
    anyhow::ensure!(report.verdict == Verdict::Failed);
    Ok(())
}

#[test]
fn coverage_counts_methods_and_never_more_than_the_tool_did() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let mut project = project(root.path(), "C.cs")?;
    let method = |name: &str, start, end| Method {
        name: name.to_owned(),
        start,
        end,
    };
    let methods = vec![method("C.A", 1, 3), method("C.B", 4, 9)];
    drop(project.inventory.insert("C.cs".to_owned(), methods));
    let uncovered = FileCoverage {
        uncovered: vec![method("C.A", 1, 3)],
    };
    let coverage = |methods, covered| Checks {
        coverage: Coverage {
            methods,
            covered,
            files: [(
                "C.cs".to_owned(),
                FileCoverage {
                    uncovered: uncovered.uncovered.clone(),
                },
            )]
            .into(),
        },
        ..Checks::default()
    };
    for (methods, covered, expected) in [
        (2, 1, Some((1, 50))),
        (2, 0, Some((0, 0))),
        (3, 3, Some((1, 33))),
        (0, 0, None),
    ] {
        let report = build(
            &project.root.join("leantesting.json"),
            &project,
            &coverage(methods, covered),
            &proved(),
        );
        let shown = report
            .coverage
            .map(|found| (found.proved_methods, found.coverage_percent));
        anyhow::ensure!(shown == expected, "{shown:?} for {covered}/{methods}");
    }
    let report = build(
        &project.root.join("leantesting.json"),
        &project,
        &coverage(2, 1),
        &proved(),
    );
    let symbol = report
        .obligations
        .first()
        .and_then(|row| Some(row.bridge.as_ref()?.symbol_name.clone()));
    anyhow::ensure!(
        symbol.as_deref() == Some("C.B"),
        "most of L3-L5 is in B: {symbol:?}"
    );
    let missing = report.coverage.context("coverage")?.unproved_symbols;
    anyhow::ensure!(
        missing.len() == 1 && missing.iter().all(|place| place.range == lines(0, 2)),
        "{missing:?}"
    );
    Ok(())
}

/// A law is never credited to a method it does not speak about.
#[test]
fn a_law_between_two_methods_names_its_own_lines() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let mut project = project(root.path(), "C.cs")?;
    let method = |name: &str, start, end| Method {
        name: name.to_owned(),
        start,
        end,
    };
    for (methods, expected) in [
        (
            vec![method("C.Before", 1, 2), method("C.After", 6, 9)],
            "C.cs L3-L5",
        ),
        (
            vec![method("C.Edge", 1, 3), method("C.After", 6, 9)],
            "C.Edge",
        ),
        (vec![method("C.All", 3, 5), method("C.Some", 5, 9)], "C.All"),
        (Vec::new(), "C.cs L3-L5"),
    ] {
        drop(project.inventory.insert("C.cs".to_owned(), methods));
        let named = project
            .laws
            .first()
            .map(|law| symbol_name(&project, law, "C.cs"));
        anyhow::ensure!(
            named.as_deref() == Some(expected),
            "{named:?}, expected {expected}"
        );
    }
    Ok(())
}

#[test]
fn source_lines_are_read_strictly() {
    for (text, expected) in [
        ("L7-L21", Some((7, 21))),
        ("L7", Some((7, 7))),
        (" l7 - l9 ", Some((7, 9))),
        ("7-9", Some((7, 9))),
        ("", None),
        ("L0-L3", None),
        ("L9-L7", None),
        ("Lx-L7", None),
        ("L-3", None),
    ] {
        assert_eq!(span(text), expected, "{text:?}");
    }
}

#[test]
fn one_source_is_one_source_however_it_is_spelt() {
    assert!(same_source(r"src\Größe.fs", "src/Größe.fs"));
    assert!(!same_source("src/A.fs", "src/B.fs") && !same_source("A.fs", "src/A.fs"));
    assert_eq!(same_source("SRC/a.fs", "src/A.fs"), cfg!(windows));
}
