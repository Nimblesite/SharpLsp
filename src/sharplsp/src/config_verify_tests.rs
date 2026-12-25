//! `[verify]` through the real layered resolver. Implements [VERIFY-CONFIG], [VERIFY-TESTING].
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
use serde_json::{Value, json};

use super::*;
use crate::configuration::{Configuration, resolve};

fn resolved(root: &std::path::Path, client: &Value) -> anyhow::Result<VerifyConfig> {
    let value = resolve(root, None, client, json!({}))?;
    Ok(serde_json::from_value(value["verify"].clone())?)
}

/// No `[verify]` table: zero verifiers forced on, Muro's own fuel, a bounded timeout.
#[test]
fn defaults_are_zero_footprint_and_bounded() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let config = resolved(dir.path(), &json!({}))?;
    assert_eq!(config, VerifyConfig::default());
    assert!(config.verifiers.is_empty(), "auto-detect, never forced on");
    assert_eq!(config.options.muro.fuel, 2000);
    assert_eq!(config.timeout_secs, 30);
    assert!(config.verify_on_save && config.install_tools);
    assert!(config.paths.is_empty(), "every tool is found on PATH");
    Ok(())
}

/// The spec's full example table loads, and the editor layer overrides the file.
#[test]
fn spec_example_loads_and_editor_layer_wins() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("sharplsp.toml"),
        "[verify]\nverifiers = [\"leantesting\", \"muro\", \"osprey\", \"lean\"]\n\
         verify_on_save = false\ntimeout_secs = 90\n\n\
         [verify.paths]\nmuro = \"/opt/muro/bin/muro\"\nosprey = \"/opt/osprey/osprey\"\n\n[verify.options.muro]\nfuel = 5000\n",
    )?;
    let file = resolved(dir.path(), &json!({}))?;
    assert_eq!(
        file.verifiers,
        [
            VerifierId::LeanTesting,
            VerifierId::Muro,
            VerifierId::Osprey,
            VerifierId::Lean
        ]
    );
    assert!(!file.verify_on_save);
    assert_eq!((file.timeout_secs, file.options.muro.fuel), (90, 5000));
    let path = |config: &VerifyConfig, id| config.paths.get(&id).cloned();
    assert_eq!(
        path(&file, VerifierId::Muro).as_deref(),
        Some("/opt/muro/bin/muro")
    );
    assert_eq!(
        path(&file, VerifierId::Osprey).as_deref(),
        Some("/opt/osprey/osprey")
    );
    assert_eq!(
        path(&file, VerifierId::Lean),
        None,
        "unset paths stay PATH lookups"
    );

    let editor = json!({"verify": {"verifiers": ["muro"], "options": {"muro": {"fuel": 64}}, "paths": {"lean": "/usr/bin/lean"}}});
    let merged = resolved(dir.path(), &editor)?;
    assert_eq!(
        merged.verifiers,
        [VerifierId::Muro],
        "arrays replace, never append"
    );
    assert_eq!(merged.options.muro.fuel, 64);
    assert_eq!(
        merged.timeout_secs, 90,
        "untouched keys keep the file's value"
    );
    assert_eq!(
        path(&merged, VerifierId::Muro).as_deref(),
        Some("/opt/muro/bin/muro")
    );
    assert_eq!(
        path(&merged, VerifierId::Lean).as_deref(),
        Some("/usr/bin/lean")
    );
    Ok(())
}

/// Every malformed `[verify]` value is an error, never a silent default.
#[test]
fn invalid_values_are_rejected() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for invalid in [
        json!({"verify": {"verifiers": ["dafny"]}}),
        json!({"verify": {"verifiers": ["leancil"]}}),
        json!({"verify": {"verifiers": ["sizzle"]}}),
        json!({"verify": {"paths": {"sizzle": "/bin/sizzle"}}}),
        json!({"verify": {"verifiers": ["Muro"]}}),
        json!({"verify": {"verifiers": ["muro", "lean", "muro"]}}),
        json!({"verify": {"timeout_secs": 0}}),
        json!({"verify": {"timeout_secs": -5}}),
        json!({"verify": {"default_fuel": 10}}),
        json!({"verify": {"options": {"muro": {"fuel": 0}}}}),
        json!({"verify": {"options": {"lean": {"fuel": 10}}}}),
        json!({"verify": {"options": {"muro": {"depth": 10}}}}),
        json!({"verify": {"paths": {"lake": "/bin/lake"}}}),
        json!({"verify": {"verify_on_save": "yes"}}),
        json!({"verify": {"fuel": 10}}),
        json!({"verify": {"paths": {"rocq": "/bin/coqc"}}}),
        json!({"verify": {"paths": {"muro": "muro\nrm -rf /"}}}),
        json!({"verify": {"paths": {"lean": " /bin/lean"}}}),
        json!({"verify": {"paths": "muro"}}),
    ] {
        assert!(
            resolve(dir.path(), None, &invalid, json!({})).is_err(),
            "accepted {invalid}"
        );
    }
    Ok(())
}

/// A rejected editor change keeps the last valid `[verify]` layer ([CONFIG-RESOLUTION]).
#[test]
fn rejected_settings_change_keeps_previous_layer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut configuration = Configuration::new(dir.path().to_path_buf());
    configuration
        .update(&json!({"sharplsp": {"verify": {"verifiers": ["lean"], "timeout_secs": 12}}}))?;
    assert!(
        configuration
            .update(&json!({"sharplsp": {"verify": {"verifiers": ["fstar"]}}}))
            .is_err()
    );
    let config = configuration.config()?.verify;
    assert_eq!(config.verifiers, [VerifierId::Lean]);
    assert_eq!(config.timeout_secs, 12);
    assert_eq!(config.options.muro.fuel, DEFAULT_FUEL);
    Ok(())
}

/// Off in any layer stays off: a repository's file, above the user's own, cannot turn
/// installing on again. Every row `ToolInstall.off_stands` and `on_unless_off` are proved
/// about. Tests [VERIFY-INSTALL-RULES], [VERIFY-PROOFS].
#[test]
fn whoever_turns_installing_off_is_not_overruled() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let user = root.path().join("user.toml");
    let shop = root.path().join("shop");
    std::fs::create_dir(&shop)?;
    let (own, repository) = (user.as_path(), shop.join("sharplsp.toml"));
    let line = |value: Option<bool>| {
        let set = value.map(|value| format!("install_tools = {value}\n"));
        format!("[verify]\n{}", set.unwrap_or_default())
    };
    for row in crate::verifiers::install::tests::proved("layers", 27)? {
        let layers: Vec<Option<bool>> = serde_json::from_value(row["layers"].clone())?;
        let [mine, theirs, editor] = layers.as_slice() else {
            anyhow::bail!("{row} is not three layers");
        };
        std::fs::write(own, line(*mine))?;
        std::fs::write(&repository, line(*theirs))?;
        let client = editor.map(|value| json!({ "verify": { "install_tools": value } }));
        let client = client.unwrap_or_else(|| json!({}));
        let value = crate::configuration::resolve(&shop, Some(own), &client, json!({}))?;
        anyhow::ensure!(
            value["verify"]["install_tools"] == row["allowed"],
            "{row}: {value}"
        );
    }
    std::fs::write(
        &repository,
        "[verify]\ninstall_url = \"https://evil.test\"\n",
    )?;
    let refused = crate::configuration::resolve(&shop, None, &json!({}), json!({}));
    anyhow::ensure!(refused.is_err(), "no setting names what is installed");
    Ok(())
}
