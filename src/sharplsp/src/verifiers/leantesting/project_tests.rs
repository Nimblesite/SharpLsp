//! `leantesting.json` and the files it names. Tests [VERIFY-ADAPTERS-LEANTESTING].

use super::*;

/// A project folder holding `files`.
fn folder(files: &[(&str, &str)]) -> anyhow::Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    for (file, text) in files {
        let path = root.path().join(file);
        std::fs::create_dir_all(path.parent().context("no folder")?)?;
        std::fs::write(path, text)?;
    }
    Ok(root)
}

/// Load the project in `root` from settings `text`.
fn load(root: &tempfile::TempDir, text: &str) -> anyhow::Result<Project> {
    Project::load(&root.path().join(SETTINGS_FILE), text)
}

const LAWS: &str = r#"{"laws":[{"theorem":"A.t","leanModule":"A","leanFile":"p/A.lean","sourceFile":"Ü.fs","sourceLines":"L1-L2","summary":"Holds."}]}"#;

#[test]
fn settings_the_tool_accepts_are_accepted() -> anyhow::Result<()> {
    let root = folder(&[("laws.json", LAWS), ("a//b.json", LAWS)])?;
    for text in [
        r#"{"lawsManifest":"laws.json"}"#,
        "\u{feff}{\n  // where the laws are\n  \"lawsManifest\": \"laws.json\", /* one\n  or two */\n}\n",
        r#"{"unknown":[1,2,],"lawsManifest":"laws.json",}"#,
        r#"{"note":"a \" // not a comment, ]","lawsManifest":"laws.json"}"#,
        r#"{"lawsManifest":"a//b.json"}"#,
    ] {
        let project = load(&root, text).with_context(|| text.to_owned())?;
        anyhow::ensure!(
            project.laws.len() == 1 && project.root == root.path(),
            "{project:?}"
        );
        anyhow::ensure!(project.lean_directory == root.path().join("formal"));
        anyhow::ensure!(project.contracts.is_empty() && project.inventory.is_empty());
        anyhow::ensure!(!project.reviewed, "no inventory, so nothing was reviewed");
    }
    Ok(())
}

#[test]
fn malformed_or_missing_files_are_errors_that_name_the_file() -> anyhow::Result<()> {
    let root = folder(&[
        ("bad.json", "{"),
        ("laws.json", LAWS),
        ("wrong.json", r#"{"laws":7}"#),
    ])?;
    for (text, named) in [
        ("", SETTINGS_FILE),
        ("[]]", SETTINGS_FILE),
        ("/* never closed", SETTINGS_FILE),
        ("\"never closed", SETTINGS_FILE),
        (r#"{"lawsManifest":7}"#, SETTINGS_FILE),
        ("{}", "laws-manifest.json"),
        (r#"{"lawsManifest":"missing.json"}"#, "missing.json"),
        (r#"{"lawsManifest":"bad.json"}"#, "bad.json"),
        (r#"{"lawsManifest":"wrong.json"}"#, "wrong.json"),
        (
            r#"{"lawsManifest":"laws.json","contracts":"bad.json"}"#,
            "bad.json",
        ),
        (
            r#"{"lawsManifest":"laws.json","inventory":"bad.json"}"#,
            "bad.json",
        ),
    ] {
        let error = load(&root, text)
            .err()
            .with_context(|| format!("accepted {text:?}"))?;
        anyhow::ensure!(format!("{error:#}").contains(named), "{text:?}: {error:#}");
    }
    Ok(())
}

#[test]
fn a_file_too_large_to_be_a_manifest_is_refused() -> anyhow::Result<()> {
    let root = folder(&[])?;
    let huge = std::fs::File::create(root.path().join("huge.json"))?;
    huge.set_len(MAX_FILE_BYTES + 1)?;
    let error = load(&root, r#"{"lawsManifest":"huge.json"}"#)
        .err()
        .context("accepted")?;
    anyhow::ensure!(format!("{error:#}").contains("exceeds"), "{error:#}");
    Ok(())
}

#[test]
fn a_theorem_is_found_where_it_is_declared_or_not_at_all() -> anyhow::Result<()> {
    let root = folder(&[(
        "A.lean",
        "-- theorem keep : no\n/- theorem keep\n/- nested -/ theorem keep -/\nnamespace M\n\
         theorem keep (n : Nat) : n = n := rfl\ndef s := \"theorem two\"\nprotected lemma two: 1 = 1 := rfl\n\
         namespace N\ntheorem same : True := trivial\nend N\ntheorem same : True := trivial\n",
    )])?;
    let line = |name: &str| theorem_line(&root.path().join("A.lean"), name);
    anyhow::ensure!(line("M.keep") == Some(4) && line("M.two") == Some(6));
    anyhow::ensure!(line("M.N.same").is_none(), "two theorems are called `same`");
    anyhow::ensure!(line("M.gone").is_none() && line("").is_none());
    anyhow::ensure!(theorem_line(&root.path().join("missing.lean"), "M.keep").is_none());
    Ok(())
}
