//! The compiler's `solution/read` model, as the Solution Explorer reads it.

use serde::Deserialize;

use super::SolutionFolderNode;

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

/// Convert sidecar project entries to workspace-symbol project info.
pub(super) fn model_projects(model: &SolutionFileModel) -> Vec<ProjectInfo> {
    let mut projects: Vec<ProjectInfo> = model
        .projects
        .iter()
        .filter(|project| is_dotnet_project(project))
        .map(|project| project_info(project, &model.folders))
        .collect();
    projects.sort_by(|left, right| {
        left.declaration_order
            .cmp(&right.declaration_order)
            .then_with(|| left.identity.cmp(&right.identity))
    });
    projects
}

/// Convert a sidecar project DTO to local project info.
pub(super) fn project_info(
    project: &SolutionProjectEntry,
    folders: &[SolutionFolderEntry],
) -> ProjectInfo {
    ProjectInfo {
        name: project_name(project),
        path: project.path.clone(),
        identity: project.identity.clone(),
        parent_folder: parent_folder_name(project, folders),
        declaration_order: project.declaration_order,
    }
}

/// A project named directly rather than read from a solution.
pub(super) fn standalone_project(path: &str, declaration_order: usize) -> ProjectInfo {
    ProjectInfo {
        name: crate::paths::file_stem_of(path).unwrap_or_else(|| path.to_string()),
        path: path.to_string(),
        identity: path.to_string(),
        parent_folder: None,
        declaration_order,
    }
}

/// Resolve a project display name, falling back to the project file stem.
pub(super) fn project_name(project: &SolutionProjectEntry) -> String {
    if !project.display_name.is_empty() {
        return project.display_name.clone();
    }

    crate::paths::file_stem_of(&project.path).unwrap_or_else(|| project.relative_path.clone())
}

/// Resolve a project's parent solution-folder name.
pub(super) fn parent_folder_name(
    project: &SolutionProjectEntry,
    folders: &[SolutionFolderEntry],
) -> Option<String> {
    project.parent_folder.clone().or_else(|| {
        let parent_path = project.parent_folder_path.as_ref()?;
        folders
            .iter()
            .find(|folder| folder.path == *parent_path)
            .map(|folder| folder.name.clone())
    })
}

/// Convert sidecar folder entries to workspace-symbol folder nodes.
pub(super) fn model_folders(folders: &[SolutionFolderEntry]) -> Vec<SolutionFolderNode> {
    let mut ordered: Vec<&SolutionFolderEntry> = folders.iter().collect();
    ordered.sort_by_key(|folder| folder.declaration_order);
    ordered
        .into_iter()
        .map(|folder| SolutionFolderNode {
            name: folder.name.clone(),
            guid: folder.identity.clone(),
            parent_guid: parent_folder_identity(folder, folders),
        })
        .collect()
}

/// Resolve a parent folder identity from a slash-delimited folder path.
pub(super) fn parent_folder_identity(
    folder: &SolutionFolderEntry,
    folders: &[SolutionFolderEntry],
) -> Option<String> {
    folder
        .parent_path
        .as_ref()
        .and_then(|parent_path| {
            folders
                .iter()
                .find(|candidate| candidate.path == *parent_path)
                .map(|parent| parent.identity.clone())
        })
        .or_else(|| {
            let parent_name = folder.parent_name.as_ref()?;
            folders
                .iter()
                .find(|candidate| candidate.name == *parent_name)
                .map(|parent| parent.identity.clone())
        })
}

/// Count solution item files while touching every field in the sidecar DTO.
pub(super) fn solution_item_count(files: &[SolutionItemEntry]) -> usize {
    files
        .iter()
        .filter(|file| {
            !file.path.is_empty()
                || !file.relative_path.is_empty()
                || file.parent_folder.is_some()
                || file.parent_folder_path.is_some()
                || file.declaration_order > 0
        })
        .count()
}

/// Check whether the sidecar project entry is a C# or F# project.
pub(super) fn is_dotnet_project(project: &SolutionProjectEntry) -> bool {
    is_dotnet_project_path(&project.path)
        || is_dotnet_project_path(&project.relative_path)
        || is_dotnet_project_type(&project.project_type)
}

/// Check whether a path points at a C# or F# project file.
pub(crate) fn is_dotnet_project_path(path: &str) -> bool {
    crate::paths::has_extension(path, &["csproj", "fsproj"])
}

/// Check whether a project type marker identifies a C# or F# project.
pub(super) fn is_dotnet_project_type(project_type: &str) -> bool {
    crate::paths::is_extension(project_type, &["csproj", "fsproj"])
}

/// Intermediate representation of a project discovered in a solution.
pub(super) struct ProjectInfo {
    /// Project name.
    pub(super) name: String,
    /// Absolute path to the project file.
    pub(super) path: String,
    /// Stable identity from the solution model.
    pub(super) identity: String,
    /// Name of the parent solution folder, if any.
    pub(super) parent_folder: Option<String>,
    /// Zero-based declaration order from the solution model.
    pub(super) declaration_order: usize,
}
