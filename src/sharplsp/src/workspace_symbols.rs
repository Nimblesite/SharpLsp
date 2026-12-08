//! Custom `sharplsp/workspaceSymbols` request handler.
//! Implements [SE-WORKSPACE-SYMBOLS-REQUEST], [SE-SYMBOL-KINDS], and [SE-FSHARP-SYMBOLS].
//!
//! Walks all `.cs` / `.fs` files discovered via `.csproj` / `.fsproj` files
//! referenced by a `.sln` or `.slnx`, parses each with tree-sitter, and returns the
//! full code hierarchy grouped by project and namespace.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tracing::{debug, warn};

use crate::document_symbols::SidecarDocumentSymbol;
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::{LangId, TsParsers};
use crate::vfs::Vfs;

/// Each F# file's compiler symbols, by path.
type FSharpSymbols = HashMap<String, Arc<Vec<SidecarDocumentSymbol>>>;

mod file_symbols;
use file_symbols::file_symbols;

/// Request params for `sharplsp/workspaceSymbols`.
#[derive(Debug, Deserialize)]
pub struct WorkspaceSymbolsParams {
    /// Path to the `.sln` or `.slnx` file to scan.
    pub solution: String,
}

/// Full response for `sharplsp/workspaceSymbols`.
#[derive(Debug, Serialize)]
pub struct WorkspaceSymbolsResponse {
    /// Projects discovered in the solution.
    pub projects: Vec<ProjectNode>,
    /// Virtual solution folders from the solution file.
    #[serde(rename = "solutionFolders")]
    pub solution_folders: Vec<SolutionFolderNode>,
}

/// A solution folder (virtual grouping in a solution file).
#[derive(Debug, Serialize)]
pub struct SolutionFolderNode {
    /// Display name of the folder.
    pub name: String,
    /// Stable solution-folder identity from the sidecar model.
    pub guid: String,
    /// Stable identity of the parent folder, if nested.
    #[serde(rename = "parentGuid")]
    pub parent_guid: Option<String>,
}

/// A project in the solution.
#[derive(Debug, Serialize)]
pub struct ProjectNode {
    /// Project name (stem of `.csproj`/`.fsproj`).
    pub name: String,
    /// Absolute path to the project file.
    pub path: String,
    /// Symbols extracted from the project source files.
    pub symbols: Vec<FileSymbol>,
    /// Name of the parent solution folder, if any.
    #[serde(rename = "parentFolder")]
    pub parent_folder: Option<String>,
}

/// Symbols extracted from a single source file.
#[derive(Debug, Serialize)]
pub struct FileSymbol {
    /// Path to the source file.
    pub file: String,
    /// Top-level symbols in the file.
    pub symbols: Vec<SymbolNode>,
}

/// A symbol in the code hierarchy.
#[derive(Debug, Serialize)]
pub struct SymbolNode {
    /// Symbol identifier.
    pub name: String,
    /// LSP-style kind (e.g. "Class", "Method").
    pub kind: String,
    /// Optional type detail (return type, base class).
    pub detail: Option<String>,
    /// Access modifier (e.g. "public", "private").
    pub access: Option<String>,
    /// Source range of the symbol.
    pub range: SymbolRange,
    /// The declared name alone (LSP `selectionRange`): where a reveal lands,
    /// never on the attribute lines `range` starts at. [TEST-GOTO-SOURCE]
    #[serde(rename = "selectionRange")]
    pub selection_range: SymbolRange,
    /// Nested child symbols.
    pub children: Vec<SymbolNode>,
}

/// Range within a file.
#[derive(Debug, Serialize)]
pub struct SymbolRange {
    /// Start of the range.
    pub start: SymbolPosition,
    /// End of the range.
    pub end: SymbolPosition,
}

impl SymbolRange {
    /// The range from `start` to `end`, each a `(line, character)` pair.
    pub const fn new(start: (u32, u32), end: (u32, u32)) -> Self {
        Self {
            start: SymbolPosition {
                line: start.0,
                character: start.1,
            },
            end: SymbolPosition {
                line: end.0,
                character: end.1,
            },
        }
    }
}

/// Position within a file.
#[derive(Debug, Serialize)]
pub struct SymbolPosition {
    /// Zero-based line number.
    pub line: u32,
    /// Zero-based character offset.
    pub character: u32,
}

/// Sidecar DTO returned by `solution/read`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SolutionFileModel {
    /// Absolute path to the solution file.
    path: String,
    /// Solution format: `sln` or `slnx`.
    format: String,
    /// Projects in declaration order.
    projects: Vec<SolutionProjectEntry>,
    /// Solution folders in declaration order.
    folders: Vec<SolutionFolderEntry>,
    /// Solution item files that are not project nodes.
    files: Vec<SolutionItemEntry>,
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
struct SolutionProjectEntry {
    /// Project display name.
    display_name: String,
    /// Absolute project path.
    path: String,
    /// Original solution-relative project path.
    relative_path: String,
    /// Project type name, GUID, or extension.
    project_type: String,
    /// Stable identity from the solution model.
    identity: String,
    /// Parent solution folder display name.
    parent_folder: Option<String>,
    /// Parent solution folder path.
    parent_folder_path: Option<String>,
    /// Zero-based project declaration order.
    declaration_order: usize,
}

/// Sidecar DTO for a virtual solution folder.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SolutionFolderEntry {
    /// Folder display name.
    name: String,
    /// Slash-delimited folder path.
    path: String,
    /// Stable identity from the solution model.
    identity: String,
    /// Parent folder path, if nested.
    parent_path: Option<String>,
    /// Parent folder name, if nested.
    parent_name: Option<String>,
    /// Zero-based folder declaration order.
    declaration_order: usize,
}

/// Sidecar DTO for a solution item file.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SolutionItemEntry {
    /// Absolute file path.
    path: String,
    /// Original solution-relative file path.
    relative_path: String,
    /// Parent folder name.
    parent_folder: Option<String>,
    /// Parent folder path.
    parent_folder_path: Option<String>,
    /// Zero-based file declaration order.
    declaration_order: usize,
}

/// Answer `sharplsp/workspaceSymbols`. The compilers are asked only for what
/// the explorer cache lacks — read ahead of every load, so the tree never waits
/// behind one — and the projects are parsed in parallel. Runs on its own thread,
/// never the request loop. [PERF-PROGRESSIVE-LOAD]
pub fn handle(
    params: &WorkspaceSymbolsParams,
    vfs: &Vfs,
    runtime: &Handle,
    solution_sidecar: Option<&SidecarManager>,
    fsharp_sidecar: Option<&SidecarManager>,
) -> Result<WorkspaceSymbolsResponse> {
    let started = std::time::Instant::now();
    let target = Path::new(&params.solution);
    let (projects, solution_folders) = if crate::workspace_targets::is_solution(target) {
        let sidecar = solution_sidecar.context("sharplsp/workspaceSymbols requires a sidecar")?;
        let model = runtime.block_on(crate::explorer_cache::solution_model(
            &params.solution,
            sidecar,
        ))?;
        debug!(
            solution = %model.path,
            format = %model.format,
            items = solution_item_count(&model.files),
            "Solution model"
        );
        (model_projects(&model), model_folders(&model.folders))
    } else {
        let projects = crate::workspace_targets::projects_of(target)
            .iter()
            .enumerate()
            .map(|(order, path)| standalone_project(path, order))
            .collect();
        (projects, Vec::new())
    };
    let sources = runtime.block_on(project_sources(&params.solution, &projects, fsharp_sidecar));
    let fsharp = fsharp_symbols(&params.solution, &sources, vfs, runtime, fsharp_sidecar);
    let projects = parse_projects(&projects, &sources, vfs, &fsharp);
    debug!(
        projects = projects.len(),
        folders = solution_folders.len(),
        ms = started.elapsed().as_millis(),
        "sharplsp/workspaceSymbols"
    );
    Ok(WorkspaceSymbolsResponse {
        projects,
        solution_folders,
    })
}

/// Each project's source files, in project order.
async fn project_sources(
    solution: &str,
    projects: &[ProjectInfo],
    fsharp_sidecar: Option<&SidecarManager>,
) -> Vec<Vec<String>> {
    let mut sources = Vec::with_capacity(projects.len());
    for project in projects {
        let path = Path::new(&project.path);
        sources.push(
            crate::project_sources::project_source_files(solution, path, fsharp_sidecar).await,
        );
    }
    sources
}

/// Every F# file's symbols in one batched compiler request; none when the F#
/// compiler is off or cannot answer, which the log records.
fn fsharp_symbols(
    solution: &str,
    sources: &[Vec<String>],
    vfs: &Vfs,
    runtime: &Handle,
    fsharp_sidecar: Option<&SidecarManager>,
) -> FSharpSymbols {
    let files: Vec<String> = sources
        .iter()
        .flatten()
        .filter(|file| LangId::from_path(Path::new(file)) == Some(LangId::FSharp))
        .cloned()
        .collect();
    let Some(sidecar) = fsharp_sidecar.filter(|_| !files.is_empty()) else {
        return FSharpSymbols::new();
    };
    runtime
        .block_on(crate::explorer_cache::fsharp_symbols(
            solution,
            &files,
            sidecar,
            Some(vfs),
        ))
        .unwrap_or_else(|error| {
            warn!(%error, "F# explorer symbols unavailable");
            FSharpSymbols::new()
        })
}

/// Parse every project's files across the machine's cores, keeping project order.
fn parse_projects(
    projects: &[ProjectInfo],
    sources: &[Vec<String>],
    vfs: &Vfs,
    fsharp: &FSharpSymbols,
) -> Vec<ProjectNode> {
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let chunk = projects.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = projects
            .chunks(chunk)
            .zip(sources.chunks(chunk))
            .map(|(projects, sources)| {
                scope.spawn(move || {
                    let parsers = TsParsers::new();
                    projects
                        .iter()
                        .zip(sources)
                        .map(|(project, files)| {
                            build_project_node(project, files, &parsers, vfs, fsharp)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    })
}

/// Convert sidecar project entries to workspace-symbol project info.
fn model_projects(model: &SolutionFileModel) -> Vec<ProjectInfo> {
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
fn project_info(project: &SolutionProjectEntry, folders: &[SolutionFolderEntry]) -> ProjectInfo {
    ProjectInfo {
        name: project_name(project),
        path: project.path.clone(),
        identity: project.identity.clone(),
        parent_folder: parent_folder_name(project, folders),
        declaration_order: project.declaration_order,
    }
}

/// A project named directly rather than read from a solution.
fn standalone_project(path: &str, declaration_order: usize) -> ProjectInfo {
    ProjectInfo {
        name: crate::paths::file_stem_of(path).unwrap_or_else(|| path.to_string()),
        path: path.to_string(),
        identity: path.to_string(),
        parent_folder: None,
        declaration_order,
    }
}

/// Resolve a project display name, falling back to the project file stem.
fn project_name(project: &SolutionProjectEntry) -> String {
    if !project.display_name.is_empty() {
        return project.display_name.clone();
    }

    crate::paths::file_stem_of(&project.path).unwrap_or_else(|| project.relative_path.clone())
}

/// Resolve a project's parent solution-folder name.
fn parent_folder_name(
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
fn model_folders(folders: &[SolutionFolderEntry]) -> Vec<SolutionFolderNode> {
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
fn parent_folder_identity(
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
fn solution_item_count(files: &[SolutionItemEntry]) -> usize {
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
fn is_dotnet_project(project: &SolutionProjectEntry) -> bool {
    is_dotnet_project_path(&project.path)
        || is_dotnet_project_path(&project.relative_path)
        || is_dotnet_project_type(&project.project_type)
}

/// Check whether a path points at a C# or F# project file.
pub(crate) fn is_dotnet_project_path(path: &str) -> bool {
    crate::paths::has_extension(path, &["csproj", "fsproj"])
}

/// Check whether a project type marker identifies a C# or F# project.
fn is_dotnet_project_type(project_type: &str) -> bool {
    crate::paths::is_extension(project_type, &["csproj", "fsproj"])
}

/// Intermediate representation of a project discovered in a solution.
struct ProjectInfo {
    /// Project name.
    name: String,
    /// Absolute path to the project file.
    path: String,
    /// Stable identity from the solution model.
    identity: String,
    /// Name of the parent solution folder, if any.
    parent_folder: Option<String>,
    /// Zero-based declaration order from the solution model.
    declaration_order: usize,
}

/// A project's node: each source file's symbols, C# from tree-sitter and F#
/// from the compiler's batched answer. `[SE-FSHARP-SYMBOLS]`
fn build_project_node(
    project: &ProjectInfo,
    files: &[String],
    parsers: &TsParsers,
    vfs: &Vfs,
    fsharp: &FSharpSymbols,
) -> ProjectNode {
    let symbols = files
        .iter()
        .filter_map(|file| file_symbols(file, parsers, vfs, fsharp).ok())
        .filter(|fs| !fs.symbols.is_empty())
        .collect();
    ProjectNode {
        name: project.name.clone(),
        path: project.path.clone(),
        symbols,
        parent_folder: project.parent_folder.clone(),
    }
}

#[cfg(test)]
#[path = "workspace_symbols_tests.rs"]
mod tests;
