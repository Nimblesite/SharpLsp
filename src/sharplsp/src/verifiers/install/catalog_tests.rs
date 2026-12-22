//! Tests [VERIFY-INSTALL-PINS]: what this build may download, and for which computers.

use super::*;
use crate::verifiers::backends;

/// The computers `SharpLsp` is released for, and `win32-arm64`, which runs its x64 build.
const PLATFORMS: [&str; 6] = [
    "linux-x64",
    "linux-arm64",
    "darwin-x64",
    "darwin-arm64",
    "win32-x64",
    "win32-arm64",
];

#[tokio::test]
async fn every_system_is_pinned_under_its_own_name() -> anyhow::Result<()> {
    let catalog = Catalog::pinned();
    let ctx = lspkit_server::verify::VerifyContext {
        workspace_root: None,
        config: lspkit_server::verify::VerifyConfig::default(),
    };
    for (system, backend) in backends() {
        let tool = catalog.tool(system);
        let tool = tool.ok_or_else(|| anyhow::anyhow!("{system:?} has no pin"))?;
        let info = backend.info(&ctx).await;
        anyhow::ensure!(tool.name == info.display_name, "{tool:?}");
        anyhow::ensure!(!tool.version.is_empty() && !tool.command().contains('/'));
        anyhow::ensure!((tool.kind == Kind::DotnetTool) != tool.package.is_empty());
        anyhow::ensure!(catalog.needs(system).last() == Some(&system));
    }
    let needs = catalog.needs(VerifierId::LeanTesting);
    anyhow::ensure!(needs == [VerifierId::Lean, VerifierId::LeanTesting]);
    anyhow::ensure!(catalog.needs(VerifierId::Muro) == [VerifierId::Muro]);
    Ok(())
}

#[test]
fn every_download_is_secure_and_hashed() -> anyhow::Result<()> {
    let catalog = Catalog::pinned();
    for (system, _) in backends() {
        let tool = catalog.tool(system);
        let tool = tool.ok_or_else(|| anyhow::anyhow!("{system:?}"))?;
        let mut pins = PLATFORMS.iter().filter_map(|platform| tool.pin(platform));
        anyhow::ensure!(pins.clone().count() > 0, "{system:?} has no download");
        anyhow::ensure!(pins.all(|pin| {
            let hexadecimal = |digit: char| digit.is_ascii_digit() || ('a'..='f').contains(&digit);
            pin.url.starts_with("https://")
                && pin.sha256.len() == 64
                && pin.sha256.chars().all(hexadecimal)
        }));
        let known = tool.platforms.keys();
        let mut known = known.map(String::as_str);
        anyhow::ensure!(known.all(|platform| PLATFORMS.contains(&platform)));
        let folder = tool.folder("linux-x64").unwrap_or_default();
        anyhow::ensure!(
            folder.starts_with(&format!("{}-", tool.version)),
            "{folder}"
        );
    }
    Ok(())
}

#[test]
fn a_platform_without_a_build_has_no_pin() {
    let catalog = Catalog::pinned();
    let without = |system| {
        let tool = catalog.tool(system);
        let missing = PLATFORMS.iter().filter(|platform| {
            let pin = tool.and_then(|tool| tool.pin(platform));
            pin.is_none()
        });
        missing.copied().collect::<Vec<_>>()
    };
    assert_eq!(without(VerifierId::Muro), ["win32-x64", "win32-arm64"]);
    assert_eq!(
        without(VerifierId::Osprey),
        ["linux-arm64", "darwin-x64", "win32-arm64"]
    );
    assert_eq!(without(VerifierId::Lean), ["win32-arm64"]);
    assert_eq!(without(VerifierId::LeanTesting), Vec::<&str>::new());
}

#[test]
fn platforms_read_as_words() {
    let words = PLATFORMS.map(in_words);
    let expected = [
        "Linux x64",
        "Linux arm64",
        "macOS on Intel",
        "macOS on Apple silicon",
        "Windows x64",
        "Windows arm64",
    ];
    assert_eq!(words, expected);
    assert_eq!(in_words("freebsd-x64"), "freebsd x64");
    assert_eq!(in_words("plan9"), "plan9");
    assert!(this_platform().contains('-'));
}

#[test]
fn a_damaged_lock_installs_nothing_and_says_so() {
    let error = Catalog::read("{", "linux-x64".to_owned());
    assert!(error.is_err());
    let unknown = r#"{"zeno":{"name":"Zeno","version":"1","kind":"file","executable":"zeno"}}"#;
    assert!(Catalog::read(unknown, "linux-x64".to_owned()).is_err());
    let homeless = r#"{"muro":{"name":"M","version":"1","kind":"rpm","executable":"m"}}"#;
    assert!(Catalog::read(homeless, "linux-x64".to_owned()).is_err());
}
