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
    assert!(config.verify_on_save);
    assert!(!config.generate_tests_on_verify);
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
         verify_on_save = false\ntimeout_secs = 90\n\
         generate_tests_on_verify = true\n\n[verify.paths]\nmuro = \"/opt/muro/bin/muro\"\nosprey = \"/opt/osprey/osprey\"\n\n[verify.options.muro]\nfuel = 5000\n",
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
    assert!(file.generate_tests_on_verify);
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
