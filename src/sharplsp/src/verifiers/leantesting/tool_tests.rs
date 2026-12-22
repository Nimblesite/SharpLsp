//! What `leantesting` 0.2.0 prints. Tests [VERIFY-ADAPTERS-LEANTESTING].

use super::*;

#[test]
fn stale_sources_and_violations_are_read_and_summaries_are_not() {
    let inventory = "[inventory] stale: src/Ä b.cs\n[inventory] stale: src/B.cs\n[inventory] FAIL: 2 stale files\n";
    assert_eq!(stale_sources(inventory), ["src/Ä b.cs", "src/B.cs"]);
    assert_eq!(
        stale_sources("[inventory] PASS: 1 files\n"),
        Vec::<String>::new()
    );
    let contracts = "[contracts] a.lower: pattern not found in F.cs: x < lo\n[contracts] FAIL: 2 contracts, 1 errors\n";
    let found = [(
        "a.lower".to_owned(),
        "pattern not found in F.cs: x < lo".to_owned(),
    )];
    assert_eq!(violations(contracts), found);
    assert_eq!(violations("[contracts] PASS: 1 contracts, 0 errors\n"), []);
    assert_eq!(violations(""), []);
}

#[test]
fn coverage_is_read_or_refused_but_never_guessed() {
    let printed = r#"{"methods":2,"covered":1,"percent":50,"perFile":{"C.cs":{"methods":2,"covered":1,
        "uncovered":[{"name":"C.M","start":3,"end":9,"decisions":1}]}}}
[coverage] 1/2 non-trivial methods covered (50%), 0/1 files complete"#;
    let coverage = coverage_of(printed).ok();
    assert_eq!(
        coverage
            .as_ref()
            .map(|found| (found.methods, found.covered)),
        Some((2, 1))
    );
    let uncovered = coverage.and_then(|found| found.files.get("C.cs")?.uncovered.first().cloned());
    assert_eq!(
        uncovered.map(|method| (method.name, method.start, method.end)),
        Some(("C.M".to_owned(), 3, 9))
    );
    for broken in ["", "[coverage] PASS", "{}", "{\"methods\":1", "null"] {
        assert!(coverage_of(broken).is_err(), "accepted {broken:?}");
    }
}

#[test]
fn a_refusal_is_told_in_the_tools_words() {
    assert_eq!(
        refusal("warn\n[leantesting] No sources found.\n"),
        "No sources found."
    );
    assert_eq!(refusal(""), "leantesting stopped without an answer");
}

#[test]
fn a_finding_nobody_can_read_is_an_error_never_a_clean_result() {
    let output = |success: bool, stdout: &str| ProcessOutput {
        exit_code: Some(i32::from(!success)),
        success,
        stdout: stdout.to_owned(),
        stderr: String::new(),
        duration_ms: 1,
    };
    let read = |success, stdout: &str| {
        findings(&output(success, stdout), stale_sources(stdout)).map_err(|error| error.to_string())
    };
    assert_eq!(
        read(true, "[inventory] PASS: 0 files, 0 stale\n"),
        Ok(Vec::new())
    );
    assert_eq!(
        read(false, "[inventory] stale: a.cs\n"),
        Ok(vec!["a.cs".to_owned()])
    );
    for unread in [
        "",
        "[inventory] FAIL: 1 files, 1 stale\n",
        "[inventory] outdated: a.cs\n",
    ] {
        let told = read(false, unread);
        assert!(
            told.is_err_and(|error| error.starts_with("unreadable")),
            "{unread:?}"
        );
    }
}
