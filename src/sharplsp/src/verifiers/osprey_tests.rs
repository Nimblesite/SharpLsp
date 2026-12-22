//! Reading Osprey's refusals and finding its projects. Tests [VERIFY-ADAPTERS-OSPREY].

use super::*;

#[test]
fn refusals_are_read_with_their_place_whatever_the_path_holds() {
    let read = |line: &str| {
        refusal(line).map(|found| (found.file, found.line, found.column, found.message))
    };
    let at = |file: &str, line, column, message: &str| {
        Some((PathBuf::from(file), line, column, message.to_owned()))
    };
    assert_eq!(
        read("a.osp:1:3: The `f` calls: `g`"),
        at("a.osp", 0, 3, "The `f` calls: `g`")
    );
    assert_eq!(
        read("/p q/ü.ospml:12: discipline-error: none"),
        at("/p q/ü.ospml", 11, 0, "discipline-error: none")
    );
    assert_eq!(read(r"C:\p\a.osp:4:0: no"), at(r"C:\p\a.osp", 3, 0, "no"));
    // The project gave the file its discipline, so no line of it is to blame.
    let unprovided = "discipline-error: no dependency registers the type discipline `bounded`";
    for file in ["/p q/ü.ospml", "a.osp", r"C:\p\a.osp"] {
        assert_eq!(
            read(&format!("{file}: {unprovided}")),
            at(file, 0, 0, unprovided)
        );
    }
    for unplaced in [
        "",
        "/p/osprey.toml: `types` is not text",
        "bounded/unknown: argument `p` has no bound",
        "nothing here",
    ] {
        assert_eq!(read(unplaced), None, "{unplaced:?}");
    }
}

#[test]
fn a_failure_without_a_place_is_an_error_not_a_verdict() {
    let output = |stderr: &str| ProcessOutput {
        exit_code: Some(101),
        success: false,
        stdout: String::new(),
        stderr: stderr.to_owned(),
        duration_ms: 1,
    };
    let told = |stderr: &str| refused(&output(stderr), None).map_err(|error| error.to_string());
    assert_eq!(told("\npanicked at x\n"), Err("panicked at x".to_owned()));
    assert_eq!(told(""), Err("osprey stopped without an answer".to_owned()));
    let unprovided = "/p/a.osp: discipline-error: no dependency registers `bounded`\n";
    assert!(told(unprovided).is_ok_and(|check| !check.passed && check.refusals.len() == 1));
    assert!(told("a.osp:1:3: no\n").is_ok_and(|check| !check.passed && check.refusals.len() == 1));
}

#[test]
fn only_sources_of_one_project_change_each_others_verdicts() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    for file in [
        "one/osprey.toml",
        "one/src/a.osp",
        "one/src/deep/b.ospml",
        "two/osprey.toml",
        "two/c.osp",
        "loose.osp",
    ] {
        let path = root.path().join(file);
        std::fs::create_dir_all(paths::directory_of(&path).unwrap_or_default())?;
        std::fs::write(path, "")?;
    }
    let shares = |proof: &str, edited: &str| {
        shares_project(&root.path().join(proof), &root.path().join(edited))
    };
    for (proof, edited, expected) in [
        ("one/src/a.osp", "one/src/deep/b.ospml", true),
        ("one/src/a.osp", "one/osprey.toml", true),
        ("one/src/a.osp", "two/c.osp", false),
        ("one/src/a.osp", "loose.osp", false),
        ("loose.osp", "loose.osp", false),
        ("one/src/a.osp", "one/src/Program.fs", false),
        ("one/osprey.toml", "one/src/a.osp", false),
    ] {
        anyhow::ensure!(shares(proof, edited) == expected, "{proof} {edited}");
    }
    Ok(())
}

#[test]
fn a_project_may_give_every_source_one_discipline() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    for (manifest, expected) in [
        (
            "[project]\nname = \"p\"\ntypes = \"bounded\"\n",
            Some("bounded"),
        ),
        ("[project]\nname = \"p\"\n", None),
        ("types = \"bounded\"\n", None),
        ("[project]\ntypes = 7\n", None),
        ("[project\n", None),
    ] {
        std::fs::write(root.path().join(PROJECT_FILE), manifest)?;
        anyhow::ensure!(
            project_types(root.path()).as_deref() == expected,
            "{manifest}"
        );
    }
    anyhow::ensure!(project_types(&root.path().join("gone")).is_none());
    Ok(())
}
