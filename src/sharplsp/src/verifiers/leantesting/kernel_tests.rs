//! What Lean says about a law, and which laws it is asked about.
//! Tests [VERIFY-ADAPTERS-LEANTESTING], [VERIFY-INVARIANTS-SOUNDNESS].

use super::*;

/// The law `theorem` in `module`.
fn law(module: &str, theorem: &str) -> Law {
    Law {
        lean_module: module.to_owned(),
        theorem: theorem.to_owned(),
        ..Law::default()
    }
}

/// One `lean --json` line.
fn said(line: i64, severity: &str, data: &str) -> String {
    serde_json::json!({ "severity": severity, "data": data, "pos": { "line": line, "column": 0 } })
        .to_string()
}

#[test]
fn the_probe_asks_every_axiom_question_before_every_declaration() {
    let (first, second, third) = (law("B", "B.x"), law("A", "A.y"), law("B", "B.z"));
    let (text, line) = probe(&[&first, &second, &third]);
    let expected = "import A\nimport B\n#print axioms B.x\n#print axioms A.y\n#print axioms B.z\n#print B.x\n#print A.y\n#print B.z\n";
    assert_eq!((text.as_str(), line), (expected, 2));
}

#[test]
fn only_a_theorem_lean_accepts_without_assumptions_is_proved() {
    let unknown_name = "unknown constant 'A.t'";
    let clean = "'A.t' does not depend on any axioms";
    let cases = [
        (
            vec![
                said(2, "information", clean),
                said(3, "information", "theorem A.t : 1 = 1"),
            ],
            Verdict::Proved,
        ),
        (
            vec![
                said(
                    2,
                    "information",
                    "'A.t' depends on axioms: [propext, Quot.sound]",
                ),
                said(3, "information", "protected theorem A.t : 1 = 1"),
            ],
            Verdict::Proved,
        ),
        (
            vec![
                said(2, "information", clean),
                said(3, "information", "def A.t : Nat := 1"),
            ],
            unknown(UnknownReason::Unsupported),
        ),
        (
            vec![
                said(2, "information", clean),
                said(3, "information", "def A.t : theorem_like := x"),
            ],
            unknown(UnknownReason::Unsupported),
        ),
        (
            vec![
                said(2, "information", "'A.t' depends on axioms: [sorryAx]"),
                said(3, "information", "theorem A.t : 1 = 2"),
            ],
            unknown(UnknownReason::Hole),
        ),
        (
            vec![
                said(2, "information", "'A.t' depends on axioms: [A.trust]"),
                said(3, "information", "theorem A.t : 1 = 2"),
            ],
            unknown(UnknownReason::AxiomDependency),
        ),
        (
            vec![said(3, "information", "theorem A.t : 1 = 1")],
            unknown(UnknownReason::AxiomDependency),
        ),
        (
            vec![
                said(2, "error", unknown_name),
                said(3, "error", unknown_name),
            ],
            Verdict::Failed,
        ),
        (
            vec![said(2, "information", clean)],
            unknown(UnknownReason::Unsupported),
        ),
        (
            vec!["Killed".to_owned()],
            unknown(UnknownReason::Unsupported),
        ),
        (Vec::new(), unknown(UnknownReason::Unsupported)),
    ];
    for (lines, expected) in cases {
        let proofs = answers(&lines.join("\n"), 1, 1);
        assert_eq!(proofs.len(), 1);
        for proof in proofs {
            assert_eq!(proof.verdict, expected, "{lines:?}");
            assert_eq!(
                proof.reason.is_none(),
                expected == Verdict::Proved,
                "{proof:?}"
            );
        }
    }
}

#[test]
fn an_answer_belongs_to_its_own_question() {
    let lines = [
        said(2, "information", "'A.a' does not depend on any axioms"),
        said(3, "error", "unknown constant 'A.b'"),
        said(4, "information", "theorem A.a : True"),
        said(5, "error", "unknown constant 'A.b'"),
    ];
    let verdicts: Vec<Verdict> = answers(&lines.join("\n"), 1, 2)
        .into_iter()
        .map(|proof| proof.verdict)
        .collect();
    assert_eq!(verdicts, [Verdict::Proved, Verdict::Failed]);
}

#[test]
fn a_name_that_is_more_than_a_name_is_never_given_to_lean() {
    for name in ["A", "A.b", "Über.größe'", "_x.y?", "A.b!"] {
        assert!(speakable(&law(name, name)), "{name}");
    }
    for name in [
        "",
        ".",
        "A.",
        "A b",
        "A\n#eval 1",
        "A;B",
        "--help",
        "-A",
        "A/B",
        "1A",
        "«A b»",
        "A:B",
        "..",
        "A,B",
    ] {
        assert!(!speakable(&law(name, "A.t")), "module {name:?}");
        assert!(!speakable(&law("A", name)), "theorem {name:?}");
    }
}

#[test]
fn a_failed_build_is_told_in_lakes_words() {
    let output = |stdout: &str, stderr: &str| ProcessOutput {
        exit_code: Some(1),
        success: false,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        duration_ms: 1,
    };
    let told = first_error(&output(
        "info: x\nerror: Laws.lean:9:2: type mismatch\nerror: later",
        "",
    ));
    assert_eq!(told, "Laws.lean:9:2: type mismatch");
    assert_eq!(
        first_error(&output("", "error: no such module\n")),
        "no such module"
    );
    assert_eq!(first_error(&output("", "")), "`lake build` failed.");
}
