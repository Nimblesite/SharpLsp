//! Package-reference editing via the C# sidecar's `MSBuild` document model.
//!
//! GitHub #4 / [NUGET-XML-DOM]: `PackageReference` / `PackageVersion` edits are
//! delegated to the C# sidecar, which mutates the file through
//! `Microsoft.Build.Construction.ProjectRootElement` (formatting-preserving) and
//! saves it. The host no longer manipulates project XML as text. `MSBuild`
//! editing is language-agnostic, so this handles `.csproj`, `.fsproj`, `.props`.

use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::runtime::Runtime;

use crate::sidecar::manager::SidecarManager;
/// Result of a single-file edit operation.
#[derive(Debug, Clone)]
pub struct EditOutcome {
    /// Whether the file was actually changed on disk.
    pub modified: bool,
    /// Human-readable description of what happened.
    pub message: String,
}

/// Which element flavour the edit targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageElement {
    /// `<PackageReference Include="..." Version="..."/>`
    Reference,
    /// `<PackageReference Include="..."/>` (CPM csproj — version in props).
    ReferenceNoVersion,
    /// `<PackageVersion Include="..." Version="..."/>` (Directory.Packages.props).
    Version,
}

impl PackageElement {
    /// Wire tag understood by the sidecar's `PackageEditRequest.ElementKind`.
    fn kind(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::ReferenceNoVersion => "referenceNoVersion",
            Self::Version => "version",
        }
    }
}

/// Sidecar request payload (positional — must match C# `PackageEditRequest`
/// `[Key(0..3)]`).
#[derive(serde::Serialize)]
struct EditRequest {
    /// Absolute path to the project / props file to edit.
    file_path: String,
    /// Package id (the item's `Include`).
    package_id: String,
    /// Version to write (empty for removal / `referenceNoVersion`).
    version: String,
    /// `reference` | `referenceNoVersion` | `version`.
    element_kind: String,
}

/// Sidecar response payload (positional — must match C# `PackageEditResult`).
#[derive(serde::Deserialize)]
struct EditResponse {
    /// Whether the file changed on disk.
    modified: bool,
    /// Human-readable description of what happened.
    message: String,
}

/// Add (or version-update) a package entry via the sidecar.
pub fn add_package(
    sidecar: &Arc<SidecarManager>,
    runtime: &Runtime,
    file_path: &str,
    package_id: &str,
    version: &str,
    element: PackageElement,
) -> Result<EditOutcome> {
    runtime.block_on(add_package_async(
        sidecar, file_path, package_id, version, element,
    ))
}

/// Async form of [`add_package`] for tasks already running on the tokio runtime.
pub async fn add_package_async(
    sidecar: &Arc<SidecarManager>,
    file_path: &str,
    package_id: &str,
    version: &str,
    element: PackageElement,
) -> Result<EditOutcome> {
    let request = EditRequest {
        file_path: file_path.to_string(),
        package_id: package_id.to_string(),
        version: version.to_string(),
        element_kind: element.kind().to_string(),
    };
    round_trip_async(sidecar, "project/addPackage", request, file_path).await
}

/// Remove a package entry via the sidecar.
pub fn remove_package(
    sidecar: &Arc<SidecarManager>,
    runtime: &Runtime,
    file_path: &str,
    package_id: &str,
    element: PackageElement,
) -> Result<EditOutcome> {
    dispatch(
        sidecar,
        runtime,
        "project/removePackage",
        file_path,
        package_id,
        "",
        element,
    )
}

/// Where the new element lands relative to its anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompilePosition {
    /// Before the project's LAST Compile item (an F# entry point stays last).
    #[default]
    Default,
    /// Immediately before the named anchor item.
    Before,
    /// Immediately after the named anchor item.
    After,
}

impl CompilePosition {
    /// Parse the wire spelling (`default` when absent or unknown).
    pub fn parse(text: Option<&str>) -> Self {
        match text {
            Some("before") => Self::Before,
            Some("after") => Self::After,
            _ => Self::Default,
        }
    }

    /// Wire tag understood by the sidecar's `CompileInsertRequest.Position`.
    fn kind(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

/// Sidecar request payload for a Compile insert (positional — must match C#
/// `CompileInsertRequest` `[Key(0..3)]`).
#[derive(serde::Serialize)]
struct CompileInsertWire {
    /// Absolute path to the project / props file to edit.
    file_path: String,
    /// Project-relative include of the new source file.
    include: String,
    /// Existing Compile include to anchor to (empty for the default position).
    anchor_include: String,
    /// `default` | `before` | `after`.
    position: String,
}

/// Which sidecar Compile-item edit to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompileEdit {
    /// Insert a new item ([SE-ADD-FILE-REQUEST], GitHub #493).
    Add,
    /// Take an item out, either separator spelling ([SE-REMOVE-FILE-REQUEST]).
    Remove,
    /// Move an existing item next to an anchor ([SE-REORDER-FILE-REQUEST]).
    Reorder,
}

impl CompileEdit {
    /// The sidecar method that performs this edit.
    pub fn sidecar_method(self) -> &'static str {
        match self {
            Self::Add => "project/addCompileItem",
            Self::Remove => "project/removeCompileItem",
            Self::Reorder => "project/reorderCompileItems",
        }
    }
}

/// Edit a `<Compile Include>` item via the sidecar's `MSBuild` document model.
pub fn compile_item_edit(
    sidecar: &Arc<SidecarManager>,
    runtime: &Runtime,
    kind: CompileEdit,
    file_path: &str,
    include: &str,
    anchor_include: &str,
    position: CompilePosition,
) -> Result<EditOutcome> {
    let request = CompileInsertWire {
        file_path: file_path.to_string(),
        include: include.to_string(),
        anchor_include: anchor_include.to_string(),
        position: position.kind().to_string(),
    };
    round_trip(sidecar, runtime, kind.sidecar_method(), request, file_path)
}

/// Sidecar request payload for a project reference (positional — must match C#
/// `ProjectReferenceRequest` `[Key(0..1)]`).
#[derive(serde::Serialize)]
struct ProjectReferenceWire {
    /// Absolute path of the project file that gains the reference.
    file_path: String,
    /// Absolute path of the referenced project file.
    reference_path: String,
}

/// Add `<ProjectReference Include>` for `reference_path` to `file_path` via the
/// sidecar; a project that already references it changes nothing.
/// [REFACTOR-IMPORT-REFERENCE]
pub fn add_project_reference(
    sidecar: &Arc<SidecarManager>,
    runtime: &Runtime,
    file_path: &str,
    reference_path: &str,
) -> Result<EditOutcome> {
    let request = ProjectReferenceWire {
        file_path: file_path.to_string(),
        reference_path: reference_path.to_string(),
    };
    round_trip(
        sidecar,
        runtime,
        "project/addProjectReference",
        request,
        file_path,
    )
}

/// Serialize the request, round-trip it through the sidecar, and decode the outcome.
fn dispatch(
    sidecar: &Arc<SidecarManager>,
    runtime: &Runtime,
    method: &str,
    file_path: &str,
    package_id: &str,
    version: &str,
    element: PackageElement,
) -> Result<EditOutcome> {
    let request = EditRequest {
        file_path: file_path.to_string(),
        package_id: package_id.to_string(),
        version: version.to_string(),
        element_kind: element.kind().to_string(),
    };
    round_trip(sidecar, runtime, method, request, file_path)
}

/// Shared tail of every sidecar edit: serialize, request, decode. The context
/// names the file so failures point at the edit that failed.
fn round_trip<Req: serde::Serialize>(
    sidecar: &Arc<SidecarManager>,
    runtime: &Runtime,
    method: &str,
    request: Req,
    file_path: &str,
) -> Result<EditOutcome> {
    runtime.block_on(round_trip_async(sidecar, method, request, file_path))
}

/// Async form of [`round_trip`].
async fn round_trip_async<Req: serde::Serialize>(
    sidecar: &Arc<SidecarManager>,
    method: &str,
    request: Req,
    file_path: &str,
) -> Result<EditOutcome> {
    let payload = rmp_serde::to_vec(&request)?;
    let bytes = sidecar
        .request(method, payload)
        .await
        .with_context(|| format!("sidecar {method} for {file_path}"))?;
    let response: EditResponse = rmp_serde::from_slice(&bytes)?;
    Ok(EditOutcome {
        modified: response.modified,
        message: response.message,
    })
}
