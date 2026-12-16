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
use crate::explorer_cache::Coverage;
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::{LangId, TsParsers};

/// Each F# file's compiler symbols, by path.
type FSharpSymbols = HashMap<String, Arc<Vec<SidecarDocumentSymbol>>>;

mod file_symbols;
mod model;
mod worker;
use file_symbols::file_symbols;
pub(crate) use model::SolutionFileModel;
pub(crate) use model::is_dotnet_project_path;
use model::{ProjectInfo, model_folders, model_projects, solution_item_count, standalone_project};
pub(crate) use worker::Worker;

/// Request params for `sharplsp/workspaceSymbols`.
#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct WorkspaceSymbolsParams {
    /// Path to the `.sln` or `.slnx` file to scan.
    pub solution: String,
    /// Projects only, without symbols: the editor asks each project's symbols
    /// with `sharplsp/projectSymbols` when it shows them, so a large solution's
    /// whole symbol tree never travels at once. [PERF-PROGRESSIVE-LOAD]
    #[serde(default)]
    pub lazy: bool,
}

/// Request params for `sharplsp/projectSymbols`: one project of a solution.
#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct ProjectSymbolsParams {
    /// The solution (or project or folder) the explorer shows.
    pub solution: String,
    /// The project whose symbols are wanted, by its absolute path.
    pub project: String,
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

/// Answer `sharplsp/workspaceSymbols`. The compilers are asked only for what
/// the explorer cache lacks — read ahead of every load, so the tree never waits
/// behind one — and the projects are parsed in parallel. Runs on its own thread,
/// never the request loop. [PERF-PROGRESSIVE-LOAD]
pub fn handle(
    host: &Host,
    params: &WorkspaceSymbolsParams,
    runtime: &Handle,
    solution_sidecar: Option<&SidecarManager>,
    fsharp_sidecar: Option<&SidecarManager>,
) -> Result<WorkspaceSymbolsResponse> {
    let started = std::time::Instant::now();
    let (projects, solution_folders) = listing(host, &params.solution, runtime, solution_sidecar)?;
    let projects = if params.lazy {
        projects
            .iter()
            .map(|project| node(project, Vec::new()))
            .collect()
    } else {
        let engines = Engines {
            runtime,
            fsharp: fsharp_sidecar,
        };
        symbols_of(
            host,
            &params.solution,
            &projects,
            Coverage::Solution,
            engines,
        )
    };
    debug!(
        projects = projects.len(),
        folders = solution_folders.len(),
        lazy = params.lazy,
        ms = started.elapsed().as_millis(),
        "sharplsp/workspaceSymbols"
    );
    Ok(WorkspaceSymbolsResponse {
        projects,
        solution_folders,
    })
}

/// Answer `sharplsp/projectSymbols`: one project's node, exactly as the full
/// explorer answer lists it. [PERF-PROGRESSIVE-LOAD]
pub fn project(
    host: &Host,
    params: &ProjectSymbolsParams,
    runtime: &Handle,
    solution_sidecar: Option<&SidecarManager>,
    fsharp_sidecar: Option<&SidecarManager>,
) -> Result<ProjectNode> {
    let (projects, _) = listing(host, &params.solution, runtime, solution_sidecar)?;
    let wanted = projects
        .into_iter()
        .find(|project| crate::paths::native_paths_equal(&project.path, &params.project))
        .with_context(|| format!("{} is not a project of {}", params.project, params.solution))?;
    let engines = Engines {
        runtime,
        fsharp: fsharp_sidecar,
    };
    symbols_of(
        host,
        &params.solution,
        std::slice::from_ref(&wanted),
        Coverage::Projects,
        engines,
    )
    .pop()
    .context("the project's symbols were not built")
}

/// The runtime compiler requests run on, and the F# compiler.
#[derive(Clone, Copy)]
struct Engines<'a> {
    /// Where compiler requests are awaited.
    runtime: &'a Handle,
    /// The F# compiler, which answers F# Compile items and symbols.
    fsharp: Option<&'a SidecarManager>,
}

/// The target's projects and solution folders, after any read-ahead of it.
fn listing(
    host: &Host,
    solution: &str,
    runtime: &Handle,
    solution_sidecar: Option<&SidecarManager>,
) -> Result<(Vec<ProjectInfo>, Vec<SolutionFolderNode>)> {
    let target = Path::new(solution);
    if !crate::workspace_targets::is_solution(target) {
        let projects = crate::workspace_targets::projects_of(target)
            .iter()
            .enumerate()
            .map(|(order, path)| standalone_project(path, order))
            .collect();
        return Ok((projects, Vec::new()));
    }
    // The project list needs only the model: a cached one answers at once,
    // before the read-ahead finishes the solution's symbols. [PERF-PROGRESSIVE-LOAD]
    let model = if let Some(model) = crate::explorer_cache::cached_model(host, solution) {
        model
    } else {
        let sidecar = solution_sidecar.context("sharplsp/workspaceSymbols requires a sidecar")?;
        runtime.block_on(crate::explorer_cache::read_ahead_model_ready(
            host,
            solution,
            crate::explorer_cache::READ_AHEAD_WAIT,
        ));
        runtime.block_on(crate::explorer_cache::solution_model(
            solution,
            sidecar.asking(),
        ))?
    };
    debug!(
        solution = %model.path,
        format = %model.format,
        items = solution_item_count(&model.files),
        "Solution model"
    );
    Ok((model_projects(&model), model_folders(&model.folders)))
}

/// Wait for any read-ahead of `solution`: it answers from the cache, and racing
/// it would queue this walk behind the compiler's whole load. [PERF-PROGRESSIVE-LOAD]
fn settled(host: &Host, solution: &str, runtime: &Handle) {
    runtime.block_on(crate::explorer_cache::read_ahead_settled(
        host,
        solution,
        crate::explorer_cache::READ_AHEAD_WAIT,
    ));
}

/// `projects`' nodes with their symbols: F# from one batched compiler answer,
/// C# parsed across the machine's cores.
fn symbols_of(
    host: &Host,
    solution: &str,
    projects: &[ProjectInfo],
    coverage: Coverage,
    engines: Engines<'_>,
) -> Vec<ProjectNode> {
    settled(host, solution, engines.runtime);
    let sources = engines
        .runtime
        .block_on(project_sources(solution, projects, engines.fsharp));
    let fsharp = fsharp_symbols(solution, &sources, coverage, host, engines);
    parse_projects(projects, &sources, host, &fsharp)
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
    coverage: Coverage,
    host: &Host,
    engines: Engines<'_>,
) -> FSharpSymbols {
    let files: Vec<String> = sources
        .iter()
        .flatten()
        .filter(|file| LangId::from_path(Path::new(file), &host.templates) == Some(LangId::FSharp))
        .cloned()
        .collect();
    let Some(sidecar) = engines.fsharp.filter(|_| !files.is_empty()) else {
        return FSharpSymbols::new();
    };
    engines
        .runtime
        .block_on(crate::explorer_cache::fsharp_symbols(
            solution,
            &files,
            coverage,
            sidecar.asking(),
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
    host: &Host,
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
                            build_project_node(project, files, &parsers, host, fsharp)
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

/// A project's node: each source file's symbols, C# from tree-sitter and F#
/// from the compiler's batched answer. `[SE-FSHARP-SYMBOLS]`
fn build_project_node(
    project: &ProjectInfo,
    files: &[String],
    parsers: &TsParsers,
    host: &Host,
    fsharp: &FSharpSymbols,
) -> ProjectNode {
    let symbols = files
        .iter()
        .filter_map(|file| file_symbols(file, parsers, host, fsharp).ok())
        .filter(|fs| !fs.symbols.is_empty())
        .collect();
    node(project, symbols)
}

/// `project`'s node holding `symbols`.
fn node(project: &ProjectInfo, symbols: Vec<FileSymbol>) -> ProjectNode {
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
