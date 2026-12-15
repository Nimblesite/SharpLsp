//! The packages a target installs, read from the SDK or from a props file.
//! Implements [NUGET-REQUESTS].

use anyhow::{Context, Result};

use super::{cli, parse, types};

/// Accept either a full `target` or a bare `projectPath` string for
/// backwards compatibility.
pub(super) fn resolve_target(
    target: Option<types::NuGetTarget>,
    project_path: Option<String>,
) -> Result<types::NuGetTarget> {
    if let Some(t) = target {
        return Ok(t);
    }
    if let Some(path) = project_path {
        return Ok(types::NuGetTarget::from_project_path(&path));
    }
    anyhow::bail!("missing target / projectPath")
}

/// Parse installed packages for a target.
///
/// For `project` targets, shells out to `dotnet list package --format json`
/// (the existing behaviour). For `buildProps` targets we scrape the XML
/// directly — `dotnet list` doesn't understand a props file.
pub(super) async fn list_installed_for_target(
    target: &types::NuGetTarget,
) -> Result<Vec<types::InstalledPackageInfo>> {
    match target.kind {
        types::TargetKind::Project => cli::list_installed(&target.path).await,
        types::TargetKind::BuildProps => list_props_packages(&target.path),
    }
}

/// Read `<PackageReference>` / `<PackageVersion>` entries from a props file.
fn list_props_packages(path: &str) -> Result<Vec<types::InstalledPackageInfo>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {path}"))?;
    let items = parse::read_package_items(&text, "PackageReference")
        .into_iter()
        .chain(parse::read_package_items(&text, "PackageVersion"));
    Ok(items
        .map(|item| {
            let version = item.version.unwrap_or_default();
            types::InstalledPackageInfo {
                id: item.id,
                requested_version: version.clone(),
                resolved_version: version,
            }
        })
        .collect())
}
