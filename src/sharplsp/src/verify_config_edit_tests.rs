//! Tests [VERIFY-UI-WIZARD], [VERIFY-CONFIG]: the wizard's `sharplsp.toml` edit keeps every
//! byte it does not own and never writes a file the host would refuse.
#![expect(
    clippy::panic_in_result_fn,
    reason = "tests assert and propagate fixture I/O errors with `?`"
)]

use std::path::Path;

use super::{AddVerifiersParams, add_verifiers, with_verifiers};
use crate::config_verify::VerifierId::{Lean, Leantesting, Muro};

fn params(root: &Path, verifiers: &[crate::config_verify::VerifierId]) -> AddVerifiersParams {
    AddVerifiersParams {
        workspace_root: root.to_path_buf(),
        verifiers: verifiers.to_vec(),
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn creates_the_file_then_merges_without_duplicates() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let first = add_verifiers(&params(tmp.path(), &[Muro, Leantesting]))?;
    assert_eq!(first.config_path, tmp.path().join("sharplsp.toml"));
    assert_eq!(first.verifiers, names(&["muro", "leantesting"]));
    let second = add_verifiers(&params(tmp.path(), &[Muro, Lean]))?;
    assert_eq!(second.verifiers, names(&["muro", "leantesting", "lean"]));
    let text = std::fs::read_to_string(&second.config_path)?;
    assert_eq!(text.matches("[verify]").count(), 1, "{text}");
    crate::configuration::validate_file_text(&text)?;
    Ok(())
}

#[test]
fn comments_spacing_and_other_tables_survive() -> anyhow::Result<()> {
    let source = "# team settings\n[server]\ndebounce_ms = 200 # tuned\n\n[ verify ]\nverifiers = [\n  \"lean\", # kernel\n]\ntimeout_secs = 60\n\n[fsharp]\nenabled = true\n";
    let (text, list) = with_verifiers(source, &[Lean, Muro])?;
    assert_eq!(list, names(&["lean", "muro"]));
    for kept in [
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
fn dotted_and_inline_verify_keys_are_extended_in_place() -> anyhow::Result<()> {
    let (dotted, list) = with_verifiers("verify.verifiers = [\"lean\"]\n", &[Muro])?;
    assert_eq!(list, names(&["lean", "muro"]));
    assert!(!dotted.contains("[verify]"), "{dotted}");
    crate::configuration::validate_file_text(&dotted)?;
    let (inline, list) = with_verifiers("verify = { verify_on_save = false }\n", &[Muro])?;
    assert_eq!(list, names(&["muro"]));
    crate::configuration::validate_file_text(&inline)?;
    assert!(inline.contains("verify_on_save = false"), "{inline}");
    Ok(())
}

#[test]
fn malformed_or_invalid_files_are_never_written() -> anyhow::Result<()> {
    assert!(
        with_verifiers("verify = \"muro\"\n", &[Muro]).is_err(),
        "verify must be a table"
    );
    assert!(with_verifiers("[verify]\nverifiers = \"muro\"\n", &[Muro]).is_err());
    assert!(
        with_verifiers("[verify]\nverifiers = [\"lean\", 42]\n", &[Muro]).is_err(),
        "non-string entries in verify.verifiers must fail closed"
    );
    assert!(with_verifiers("[verify\n", &[Muro]).is_err(), "not TOML");
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sharplsp.toml");
    let invalid = "[verify]\ntimeout_secs = 0\n";
    std::fs::write(&path, invalid)?;
    let err = add_verifiers(&params(tmp.path(), &[Muro])).expect_err("zero timeout is invalid");
    assert!(format!("{err:#}").contains("refusing to write"), "{err:#}");
    assert_eq!(std::fs::read_to_string(&path)?, invalid, "file untouched");
    Ok(())
}

#[test]
fn the_nearest_ancestor_file_the_host_loads_is_the_one_edited() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let nested = tmp.path().join("src").join("Ledger");
    std::fs::create_dir_all(&nested)?;
    std::fs::write(
        tmp.path().join("sharplsp.toml"),
        "[server]\ndebounce_ms = 90\n",
    )?;
    let result = add_verifiers(&params(&nested, &[Lean]))?;
    assert_eq!(result.config_path, tmp.path().join("sharplsp.toml"));
    assert!(!nested.join("sharplsp.toml").exists());
    let text = std::fs::read_to_string(&result.config_path)?;
    assert!(
        text.contains("debounce_ms = 90") && text.contains("verifiers = [\"lean\"]"),
        "{text}"
    );
    Ok(())
}
