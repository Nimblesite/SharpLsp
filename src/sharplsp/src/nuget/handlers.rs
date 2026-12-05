//! LSP custom request handlers for `sharplsp/nuget/*` operations. Implements [NUGET-REQUESTS].
//!
//! All handlers follow: deserialize params -> delegate -> serialize result.

use anyhow::{Context, Result};
use crossbeam_channel::Sender;
use lsp_server::{Message, Request};
use std::path::Path;
use std::sync::Arc;
use tokio::runtime::Runtime;
use tracing::{debug, info};

use crate::sidecar::manager::SidecarManager;

use super::restore_job::{Engines, spawn_restore};
use super::{cli, consolidate, edit, lanes, parse, search, targets, types, unused, update};

/// Handle `sharplsp/nuget/targets` — enumerate projects and props files.
pub fn handle_targets(req: Request) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/targets");
    let params: types::TargetsParams = serde_json::from_value(req.params)?;
    let response = if params.solution_projects.is_empty() {
        targets::enumerate_targets(&params.workspace_root)?
    } else {
        targets::enumerate_solution_targets(&params.workspace_root, &params.solution_projects)?
    };
    Ok(serde_json::to_value(response)?)
}

/// Handle `sharplsp/nuget/search`.
pub fn handle_search(req: Request, runtime: &tokio::runtime::Runtime) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/search");
    let params: types::SearchParams = serde_json::from_value(req.params)?;
    let target = resolve_target(params.target, params.project_path.clone())?;

    let (mut packages, total_hits) = runtime.block_on(search::search_packages(
        &params.query,
        params.prerelease,
        params.take,
        params.skip,
    ))?;

    // Cross-reference with installed packages for this target.
    let installed = runtime.block_on(list_installed_for_target(&target));
    if let Ok(installed_list) = installed {
        for pkg in &mut packages {
            if let Some(inst) = installed_list.iter().find(|i| i.id == pkg.id) {
                pkg.is_installed = true;
                pkg.installed_version = Some(inst.resolved_version.clone());
            }
        }
    }

    let response = types::SearchResponse {
        packages,
        total_hits,
    };
    Ok(serde_json::to_value(response)?)
}

/// Handle `sharplsp/nuget/versions`.
pub fn handle_versions(
    req: Request,
    runtime: &tokio::runtime::Runtime,
) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/versions");
    let params: types::VersionsParams = serde_json::from_value(req.params)?;
    let versions = runtime.block_on(search::fetch_versions(&params.package_id))?;
    let response = types::VersionsResponse { versions };
    Ok(serde_json::to_value(response)?)
}

/// Handle `sharplsp/nuget/installed`.
pub fn handle_installed(
    req: Request,
    runtime: &tokio::runtime::Runtime,
) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/installed");
    let params: types::InstalledParams = serde_json::from_value(req.params)?;
    let target = resolve_target(params.target, params.project_path)?;
    let lane = lanes::lane(&target.path)?;
    let packages = runtime.block_on(async {
        let _listing = lane.lock().await;
        list_installed_for_target(&target).await
    })?;
    let response = types::InstalledResponse { packages };
    Ok(serde_json::to_value(response)?)
}

/// Handle `sharplsp/nuget/install` — MSBuild-DOM edit (C# sidecar) + background
/// restore. [NUGET-XML-DOM]
pub fn handle_install(
    req: Request,
    runtime: &tokio::runtime::Runtime,
    sender: Sender<Message>,
    engines: Engines<'_>,
) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/install");
    let params: types::InstallParams = serde_json::from_value(req.params)?;
    runtime.block_on(install_async(params, runtime.handle(), sender, engines))
}

/// Async form of [`handle_install`] for off-loop tasks (#651).
pub(super) async fn install_async(
    params: types::InstallParams,
    handle: &tokio::runtime::Handle,
    sender: Sender<Message>,
    [csharp, fsharp]: Engines<'_>,
) -> Result<serde_json::Value> {
    let target = resolve_target(params.target, params.project_path.clone())?;
    update::ensure_current_async(
        &target,
        &params.package_id,
        params.expected_version.as_deref(),
        params.expected_requested_version.as_deref(),
    )
    .await?;

    let Some(sidecar) = csharp else {
        return no_editor_response();
    };
    let response =
        apply_install_async(sidecar, &target, &params.package_id, &params.version).await?;

    finish_with_restore(response, handle, sender, &target, [csharp, fsharp])
}

/// Pin `package_id` at `version` as a central `PackageVersion` alone, then
/// restore. Under `CentralPackageTransitivePinningEnabled` that overrides the
/// version a transitive package resolves to, with no reference in the project.
/// [PKG-VULN-FIX] [NUGET-XML-DOM]
pub(super) async fn pin_centrally_async(
    project_path: &str,
    package_id: &str,
    version: &str,
    handle: &tokio::runtime::Handle,
    sender: Sender<Message>,
    [csharp, fsharp]: Engines<'_>,
) -> Result<serde_json::Value> {
    info!("Pinning a transitive package centrally");
    let Some(sidecar) = csharp else {
        return no_editor_response();
    };
    let Some(props) = targets::find_packages_props(Path::new(project_path)) else {
        let missing = "no Directory.Packages.props above the project".to_string();
        return Ok(serde_json::to_value(failed_edit(missing))?);
    };
    let props = props.to_string_lossy().to_string();
    let element = edit::PackageElement::Version;
    let outcome = edit::add_package_async(sidecar, &props, package_id, version, element).await?;
    let response = types::PackageEditResponse {
        success: true,
        message: outcome.message,
        modified_files: outcome.modified.then_some(props).into_iter().collect(),
    };
    let target = types::NuGetTarget::from_project_path(project_path);
    finish_with_restore(response, handle, sender, &target, [csharp, fsharp])
}

/// Install `package_id` at `version` into the project at `project_path` for an
/// import quick fix, restoring in the background exactly as
/// `sharplsp/nuget/install` does. [REFACTOR-IMPORT-REFERENCE]
pub fn install_into_project(
    sidecar: &Arc<SidecarManager>,
    runtime: &tokio::runtime::Runtime,
    sender: Sender<Message>,
    project_path: &str,
    package_id: &str,
    version: &str,
) -> Result<types::PackageEditResponse> {
    let target = types::NuGetTarget::from_project_path(project_path);
    let response = runtime.block_on(apply_install_async(sidecar, &target, package_id, version))?;
    restore_if_modified(
        &response,
        runtime.handle(),
        sender,
        &target,
        [Some(sidecar), None],
    );
    Ok(response)
}

/// Handle `sharplsp/nuget/uninstall` — MSBuild-DOM edit (C# sidecar) + background
/// restore. [NUGET-XML-DOM]
pub fn handle_uninstall(
    req: Request,
    runtime: &tokio::runtime::Runtime,
    sender: Sender<Message>,
    [csharp, fsharp]: Engines<'_>,
) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/uninstall");
    let params: types::UninstallParams = serde_json::from_value(req.params)?;
    let target = resolve_target(params.target, params.project_path.clone())?;

    let Some(sidecar) = csharp else {
        return no_editor_response();
    };
    let response = apply_uninstall(sidecar, runtime, &target, &params.package_id)?;

    finish_with_restore(
        response,
        runtime.handle(),
        sender,
        &target,
        [csharp, fsharp],
    )
}

/// Message returned when no C# sidecar is available to perform an `MSBuild`
/// edit. Shared with the compile-item edit ([SE-ADD-FILE-REQUEST]).
pub(crate) const EDITOR_UNAVAILABLE: &str =
    "C# sidecar is not available to edit project files (open a workspace first)";

/// The failed package edit answered when no C# sidecar can perform it.
fn no_editor_response() -> Result<serde_json::Value> {
    Ok(serde_json::to_value(failed_edit(
        EDITOR_UNAVAILABLE.to_string(),
    ))?)
}

/// A package edit that changed nothing, with why.
fn failed_edit(message: String) -> types::PackageEditResponse {
    types::PackageEditResponse {
        success: false,
        message,
        modified_files: Vec::new(),
    }
}

/// Handle `sharplsp/nuget/unused` — detect unused direct package references.
///
/// Implements [PKG-UNUSED-REQUEST]: the language-appropriate sidecar computes
/// reference usage; the path → package mapping and intersection with the
/// project's *direct* references happen here.
pub fn handle_unused(
    req: Request,
    runtime: &Runtime,
    csharp: Option<&Arc<SidecarManager>>,
    fsharp: Option<&Arc<SidecarManager>>,
) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/unused");
    let params: types::UnusedParams = serde_json::from_value(req.params)?;
    let direct = read_direct_refs(&params.project_path)?;
    let usage = query_reference_usage(&params.project_path, runtime, csharp, fsharp)?;
    let response = types::UnusedResponse {
        unused: unused::compute_unused(&usage, &direct),
        project_path: params.project_path,
    };
    Ok(serde_json::to_value(response)?)
}

/// Read the direct `PackageReference` items declared in a project file.
fn read_direct_refs(project_path: &str) -> Result<Vec<parse::PackageItem>> {
    let text =
        std::fs::read_to_string(project_path).with_context(|| format!("read {project_path}"))?;
    Ok(parse::read_package_items(&text, "PackageReference"))
}

/// Query the language-appropriate sidecar for a project's reference usage.
fn query_reference_usage(
    project_path: &str,
    runtime: &Runtime,
    csharp: Option<&Arc<SidecarManager>>,
    fsharp: Option<&Arc<SidecarManager>>,
) -> Result<unused::ReferenceUsage> {
    let sidecar =
        pick_package_sidecar(project_path, csharp, fsharp).context("no sidecar for project")?;
    let payload = rmp_serde::to_vec(project_path)?;
    let bytes = runtime.block_on(sidecar.request("project/unusedPackages", payload))?;
    Ok(rmp_serde::from_slice(&bytes)?)
}

/// Pick the sidecar that owns a project's language (`.fsproj` → F#, else C#).
fn pick_package_sidecar<'a>(
    project_path: &str,
    csharp: Option<&'a Arc<SidecarManager>>,
    fsharp: Option<&'a Arc<SidecarManager>>,
) -> Option<&'a Arc<SidecarManager>> {
    if crate::paths::has_extension(project_path, &["fsproj"]) {
        fsharp
    } else {
        csharp
    }
}

/// Handle `sharplsp/nuget/consolidate` — hoist shared packages to props.
///
/// Implements [PKG-CONSOLIDATE-REQUEST]: pure Tier-1 work plus a single
/// background restore for the files it touched.
pub fn handle_consolidate(
    req: Request,
    runtime: &Runtime,
    sender: Sender<Message>,
    [csharp, fsharp]: Engines<'_>,
) -> Result<serde_json::Value> {
    debug!("Handling sharplsp/nuget/consolidate");
    let params: types::ConsolidateParams = serde_json::from_value(req.params)?;
    let response =
        consolidate::consolidate(&params.solution_path, params.dry_run, csharp, runtime)?;
    if !params.dry_run && !response.modified_files.is_empty() {
        let target = types::NuGetTarget::from_project_path(&params.solution_path);
        spawn_restore(
            runtime.handle(),
            sender,
            &target,
            response.modified_files.clone(),
            [csharp, fsharp],
        );
    }
    Ok(serde_json::to_value(response)?)
}

/// Fire a background restore when the operation modified files, then serialize the
/// response. Shared tail of `handle_install` and `handle_uninstall`.
fn finish_with_restore(
    response: types::PackageEditResponse,
    handle: &tokio::runtime::Handle,
    sender: Sender<Message>,
    target: &types::NuGetTarget,
    engines: Engines<'_>,
) -> Result<serde_json::Value> {
    restore_if_modified(&response, handle, sender, target, engines);
    Ok(serde_json::to_value(response)?)
}

/// Restore in the background when an edit succeeded and changed files.
fn restore_if_modified(
    response: &types::PackageEditResponse,
    handle: &tokio::runtime::Handle,
    sender: Sender<Message>,
    target: &types::NuGetTarget,
    engines: Engines<'_>,
) {
    if response.success && !response.modified_files.is_empty() {
        spawn_restore(
            handle,
            sender,
            target,
            response.modified_files.clone(),
            engines,
        );
    }
}

// ── Helpers ─────────────────────────────────────────────────────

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

/// Apply install by delegating the XML mutation to the C# sidecar.
async fn apply_install_async(
    sidecar: &Arc<SidecarManager>,
    target: &types::NuGetTarget,
    package_id: &str,
    version: &str,
) -> Result<types::PackageEditResponse> {
    if !Path::new(&target.path).exists() {
        return Ok(failed_edit(format!("target not found: {}", target.path)));
    }

    let element = pick_install_element(target);
    let outcome =
        edit::add_package_async(sidecar, &target.path, package_id, version, element).await?;

    let mut modified = modified_target(outcome.modified, target);
    modified.extend(pin_cpm_version_async(sidecar, target, package_id, version, element).await?);

    Ok(types::PackageEditResponse {
        success: true,
        message: outcome.message,
        modified_files: modified,
    })
}

/// Under central package management the project reference carries no version,
/// so the version is pinned in `Directory.Packages.props`; returns that file
/// when the pin changed it.
async fn pin_cpm_version_async(
    sidecar: &Arc<SidecarManager>,
    target: &types::NuGetTarget,
    package_id: &str,
    version: &str,
    element: edit::PackageElement,
) -> Result<Option<String>> {
    if !matches!(element, edit::PackageElement::ReferenceNoVersion) {
        return Ok(None);
    }
    let Some(props_path) = targets::find_packages_props(Path::new(&target.path)) else {
        return Ok(None);
    };
    let props = props_path.to_string_lossy().to_string();
    let outcome = edit::add_package_async(
        sidecar,
        &props,
        package_id,
        version,
        edit::PackageElement::Version,
    )
    .await?;
    Ok(outcome.modified.then_some(props))
}

/// The target's path, when the edit changed it: the start of `modified_files`.
fn modified_target(modified: bool, target: &types::NuGetTarget) -> Vec<String> {
    modified.then(|| target.path.clone()).into_iter().collect()
}

/// Apply uninstall by delegating the XML mutation to the C# sidecar.
fn apply_uninstall(
    sidecar: &Arc<SidecarManager>,
    runtime: &Runtime,
    target: &types::NuGetTarget,
    package_id: &str,
) -> Result<types::PackageEditResponse> {
    if !Path::new(&target.path).exists() {
        return Ok(failed_edit(format!("target not found: {}", target.path)));
    }

    let element = pick_install_element(target);
    let outcome = edit::remove_package(sidecar, runtime, &target.path, package_id, element)?;

    Ok(types::PackageEditResponse {
        success: outcome.modified,
        message: outcome.message,
        modified_files: modified_target(outcome.modified, target),
    })
}

/// Decide which element flavour to write for the given target.
fn pick_install_element(target: &types::NuGetTarget) -> edit::PackageElement {
    if crate::paths::has_file_name(&target.path, "Directory.Packages.props") {
        edit::PackageElement::Version
    } else if matches!(target.kind, types::TargetKind::BuildProps) {
        edit::PackageElement::Reference
    } else if targets::find_packages_props(Path::new(&target.path)).is_some() {
        edit::PackageElement::ReferenceNoVersion
    } else {
        edit::PackageElement::Reference
    }
}
