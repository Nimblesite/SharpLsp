//! Tests [VERIFY-UI-WIZARD], [VERIFY-CONFIG]: the wizard's `sharplsp.toml` edit keeps every
//! byte it does not own and never writes a file the host would refuse.
#![expect(
    clippy::panic_in_result_fn,
    reason = "tests assert and propagate fixture I/O errors with `?`"
)]

use std::path::Path;

use super::{AddParams, add, with_verifier};
use crate::config_verify::VerifierId::{self, Lean, LeanTesting, Muro, Osprey};

/// A request for `verifier` in a new project `name` under `root`.
fn params(root: &Path, name: &str, verifier: VerifierId) -> anyhow::Result<AddParams> {
    let project_path = root.join(name);
    std::fs::write(&project_path, "<Project />")?;
    Ok(AddParams {
        workspace_root: root.to_path_buf(),
        project_path,
        verifier,
    })
}

/// Every file under `root`, relative, sorted.
fn files(root: &Path) -> Vec<String> {
    let mut pending = vec![root.to_path_buf()];
    let mut found = Vec::new();
    while let Some(folder) = pending.pop() {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        for path in entries.map(|entry| entry.path()) {
            if path.is_dir() {
                found.push(format!(
                    "{}/",
                    crate::paths::relative_to(&path, root).unwrap_or_default()
                ));
                pending.push(path);
            } else {
                found.extend(crate::paths::relative_to(&path, root));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn each_system_is_added_beside_the_others_and_nothing_is_overwritten() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(
        tmp.path().join("sharplsp.toml"),
        "[verify]\nverifiers = [\"muro\"]\n",
    )?;
    for system in [Muro, LeanTesting, Osprey, Lean] {
        let request = params(tmp.path(), "Ledger.fsproj", system)?;
        let first = add(&request)?;
        assert!(first.created.contains(&first.open_file) && first.verify_file.is_file());
        assert!(first.created.iter().all(|file| file.is_file()));

        std::fs::write(&first.verify_file, "mine")?;
        let again = add(&request)?;
        assert_eq!(again.created, Vec::<std::path::PathBuf>::new());
        assert_eq!(
            again.open_file, first.verify_file,
            "the proof already there is shown"
        );
        assert_eq!(std::fs::read_to_string(&first.verify_file)?, "mine");
    }
    let text = std::fs::read_to_string(tmp.path().join("sharplsp.toml"))?;
    assert_eq!(
        text, "[verify]\nverifiers = [\"muro\", \"leantesting\", \"osprey\", \"lean\"]\n",
        "each is listed once, after the ones already there"
    );
    crate::configuration::validate_file_text(&text)?;
    Ok(())
}

#[test]
fn a_request_that_cannot_finish_leaves_nothing_behind() -> anyhow::Result<()> {
    for system in [Lean, LeanTesting, Muro, Osprey] {
        let tmp = tempfile::tempdir()?;
        let request = params(tmp.path(), "Ledger.csproj", system)?;
        std::fs::write(
            tmp.path().join("sharplsp.toml"),
            "[verify]\ntimeout_secs = 0\n",
        )?;
        let before = files(tmp.path());
        let error = add(&request).expect_err("zero timeout is invalid");
        assert!(
            format!("{error:#}").contains("refusing to write"),
            "{error:#}"
        );
        assert_eq!(files(tmp.path()), before, "{}", system.name());

        // The configuration cannot be written: the last write is the one that fails.
        let config = tmp.path().join("sharplsp.toml");
        let other = if system == Lean { "muro" } else { "lean" };
        std::fs::write(&config, format!("[verify]\nverifiers = [\"{other}\"]\n"))?;
        let mut locked = std::fs::metadata(&config)?.permissions();
        let writable = locked.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(&config, locked)?;
        let refused = add(&request);
        std::fs::set_permissions(&config, writable)?;
        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(files(tmp.path()), before, "{}", system.name());
    }
    let tmp = tempfile::tempdir()?;
    let request = params(tmp.path(), "Ledger.fsproj", LeanTesting)?;
    std::fs::create_dir(tmp.path().join("formal"))?;
    std::fs::write(tmp.path().join("formal/Laws.lean"), "-- mine")?;
    let before = files(tmp.path());
    let error = add(&request).expect_err("the author's proof is in the way");
    assert!(format!("{error:#}").contains("Laws.lean"), "{error:#}");
    assert_eq!(files(tmp.path()), before);
    Ok(())
}

#[test]
fn only_an_existing_csharp_or_fsharp_project_gets_a_proof() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut request = params(tmp.path(), "Ledger.fsproj", Lean)?;
    for wrong in ["Missing.fsproj", "Ledger.sln", ""] {
        request.project_path = tmp.path().join(wrong);
        assert!(add(&request).is_err(), "accepted {wrong:?}");
    }
    assert_eq!(files(tmp.path()), ["Ledger.fsproj"]);
    Ok(())
}

#[test]
fn comments_spacing_and_other_tables_survive() -> anyhow::Result<()> {
    let source = "# team settings\n[server]\ndebounce_ms = 200 # tuned\n\n[ verify ]\nverifiers = [\n  \"lean\", # kernel\n]\ntimeout_secs = 60\n\n[fsharp]\nenabled = true\n";
    assert_eq!(with_verifier(source, Lean)?, None, "listed already");
    let text = with_verifier(source, Muro)?.unwrap_or_default();
    for kept in [
        "\"muro\"",
        "# team settings",
        "debounce_ms = 200 # tuned",
        "# kernel",
        "timeout_secs = 60",
        "[fsharp]\nenabled = true",
    ] {
        assert!(text.contains(kept), "lost {kept:?}:\n{text}");
    }
    assert_eq!(
        text.matches("verify ]").count(),
        1,
        "no second [verify] table:\n{text}"
    );
    crate::configuration::validate_file_text(&text)?;
    Ok(())
}

#[test]
fn a_list_is_extended_where_it_stands_and_never_started() -> anyhow::Result<()> {
    for (source, extended) in [
        (
            "verify.verifiers = [\"lean\"]\n",
            "verify.verifiers = [\"lean\", \"muro\"]\n",
        ),
        (
            "verify = { verifiers = [\"lean\"], verify_on_save = false }\n",
            "verify = { verifiers = [\"lean\", \"muro\"], verify_on_save = false }\n",
        ),
    ] {
        assert_eq!(with_verifier(source, Muro)?.as_deref(), Some(extended));
        crate::configuration::validate_file_text(extended)?;
    }
    // Every system is automatic: a list of one would switch the others off.
    for automatic in [
        "",
        "[server]\ndebounce_ms = 90\n",
        "[verify]\nverify_on_save = false\n",
        "[verify]\nverifiers = []\n",
        "verify = { verify_on_save = false }\n",
    ] {
        assert_eq!(with_verifier(automatic, Muro)?, None, "{automatic:?}");
    }
    Ok(())
}

#[test]
fn malformed_or_invalid_files_are_never_written() {
    assert!(
        with_verifier("verify = \"muro\"\n", Muro).is_err(),
        "verify must be a table"
    );
    assert!(with_verifier("[verify]\nverifiers = \"muro\"\n", Muro).is_err());
    assert!(
        with_verifier("[verify]\nverifiers = [\"lean\", 42]\n", Muro).is_err(),
        "non-string entries in verify.verifiers must fail closed"
    );
    assert!(with_verifier("[verify\n", Muro).is_err(), "not TOML");
}

#[test]
fn the_nearest_ancestor_file_the_host_loads_is_the_one_edited() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let nested = tmp.path().join("src").join("Ledger");
    std::fs::create_dir_all(&nested)?;
    std::fs::write(
        tmp.path().join("sharplsp.toml"),
        "[server]\ndebounce_ms = 90\n[verify]\nverifiers = [\"muro\"]\n",
    )?;
    let _added = add(&params(&nested, "Ledger.fsproj", Lean)?)?;
    assert!(!nested.join("sharplsp.toml").exists());
    let text = std::fs::read_to_string(tmp.path().join("sharplsp.toml"))?;
    assert!(
        text.contains("debounce_ms = 90") && text.contains("verifiers = [\"muro\", \"lean\"]"),
        "{text}"
    );
    Ok(())
}
