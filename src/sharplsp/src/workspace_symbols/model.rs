//! The compiler's `solution/read` model, as the Solution Explorer reads it.

use serde::Deserialize;

/// Sidecar DTO returned by `solution/read`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SolutionFileModel {
    /// Absolute path to the solution file.
    pub(super) path: String,
    /// Solution format: `sln` or `slnx`.
    pub(super) format: String,
    /// Projects in declaration order.
    pub(super) projects: Vec<SolutionProjectEntry>,
    /// Solution folders in declaration order.
    pub(super) folders: Vec<SolutionFolderEntry>,
    /// Solution item files that are not project nodes.
    pub(super) files: Vec<SolutionItemEntry>,
}

impl SolutionFileModel {
    /// The F# projects the solution lists, by absolute path.
    pub(crate) fn fsharp_projects(&self) -> impl Iterator<Item = &str> {
        self.projects
            .iter()
            .map(|project| project.path.as_str())
            .filter(|path| crate::paths::has_extension(path, &["fsproj"]))
    }
}

/// Sidecar DTO for a project entry in the solution model.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SolutionProjectEntry {
    /// Project display name.
    pub(super) display_name: String,
    /// Absolute project path.
    pub(super) path: String,
    /// Original solution-relative project path.
    pub(super) relative_path: String,
    /// Project type name, GUID, or extension.
    pub(super) project_type: String,
    /// Stable identity from the solution model.
    pub(super) identity: String,
    /// Parent solution folder display name.
    pub(super) parent_folder: Option<String>,
    /// Parent solution folder path.
    pub(super) parent_folder_path: Option<String>,
    /// Zero-based project declaration order.
    pub(super) declaration_order: usize,
}

/// Sidecar DTO for a virtual solution folder.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SolutionFolderEntry {
    /// Folder display name.
    pub(super) name: String,
    /// Slash-delimited folder path.
    pub(super) path: String,
    /// Stable identity from the solution model.
    pub(super) identity: String,
    /// Parent folder path, if nested.
    pub(super) parent_path: Option<String>,
    /// Parent folder name, if nested.
    pub(super) parent_name: Option<String>,
    /// Zero-based folder declaration order.
    pub(super) declaration_order: usize,
}

/// Sidecar DTO for a solution item file.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SolutionItemEntry {
    /// Absolute file path.
    pub(super) path: String,
    /// Original solution-relative file path.
    pub(super) relative_path: String,
    /// Parent folder name.
    pub(super) parent_folder: Option<String>,
    /// Parent folder path.
    pub(super) parent_folder_path: Option<String>,
    /// Zero-based file declaration order.
    pub(super) declaration_order: usize,
}
