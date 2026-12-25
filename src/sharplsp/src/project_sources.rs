//! The source files a project's Solution Explorer node lists. `[SE-FSHARP-SYMBOLS]`
//!
//! A C# project lists the source files under its folder, and so does an F#
//! project whose sources are just that. An F# project that compiles anything else
//! lists its evaluated Compile items, in compile order and wherever they sit on
//! disk: a project kept in `.vscode/` that compiles `../Source/Main.fs` (#493)
//! listed nothing while only its own folder was walked. The F# sidecar decides
//! from the project XML, so an ordinary project never waits on `MSBuild` here:
//! this request runs on the host's request loop.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use lsp_server::Request;
use serde_json::{Value, json};
use tracing::{debug, warn};

use crate::sidecar::manager::{Asking, SidecarManager};
use crate::source_walk::collect_files;

/// The F# sidecar request answering a project's Compile items, full paths in order.
const COMPILE_ITEMS: &str = "project/compileItems";

/// The source files `project`'s node lists. An F# project lists its Compile
/// items, read through the explorer cache ([PERF-PROGRESSIVE-LOAD]); any other,
/// or an F# project the sidecar cannot evaluate, lists its folder, and the
/// reason is logged.
pub(crate) async fn project_source_files(
    solution: &str,
    project: &Path,
    fsharp_sidecar: Option<&SidecarManager>,
) -> Vec<String> {
    match fsharp_sidecar.filter(|_| crate::paths::has_extension(project, &["fsproj"])) {
        Some(sidecar) => {
            fsharp_sources(solution, &project.to_string_lossy(), sidecar.asking()).await
        }
        None => project.parent().map_or_else(Vec::new, find_source_files),
    }
}

/// An F# project's Compile items in compile order, else the files under its folder.
pub(crate) async fn fsharp_sources(
    solution: &str,
    project: &str,
    sidecar: Asking<'_>,
) -> Vec<String> {
    let folder = || {
        Path::new(project)
            .parent()
            .map_or_else(Vec::new, find_source_files)
    };
    match crate::explorer_cache::compile_items(solution, project, sidecar).await {
        Ok(items) if !items.is_empty() => items
            .iter()
            .filter(|item| is_fsharp_source(item))
            .cloned()
            .collect(),
        Ok(_) => folder(),
        Err(error) => {
            warn!(project, error = %error, "F# Compile items unavailable; listing the project folder");
            folder()
        }
    }
}

/// Parameters of `sharplsp/project/compileItems`.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompileItemsParams {
    /// Absolute path of the `.fsproj`.
    project_path: String,
}

/// Handle `sharplsp/project/compileItems`: an F# project's Compile items, full
/// paths in compile order, when they are anything but the files under its
/// folder, else none. "Add F# Source File" puts a new file beside the last one,
/// or beside the project when there are none. `[SE-ADD-FILE-COMMAND]`
pub(crate) fn handle_compile_items(
    req: Request,
    caller: crate::utils::Caller<'_>,
    fsharp_sidecar: Option<&Arc<SidecarManager>>,
) -> Result<Value> {
    let params: CompileItemsParams = serde_json::from_value(req.params)?;
    let sidecar = fsharp_sidecar.context("F# sidecar unavailable for project/compileItems")?;
    let items = caller.runtime.block_on(request_compile_items(
        &params.project_path,
        sidecar.asking(),
    ))?;
    debug!(project = %params.project_path, count = items.len(), "sharplsp/project/compileItems");
    Ok(json!({ "items": items }))
}

/// Ask the F# sidecar for `project`'s evaluated Compile items.
pub(crate) async fn request_compile_items(
    project: &str,
    sidecar: Asking<'_>,
) -> Result<Vec<String>> {
    let payload = rmp_serde::to_vec(project)?;
    let response = sidecar.request(COMPILE_ITEMS, payload).await?;
    Ok(rmp_serde::from_slice(&response)?)
}

/// An implementation file: a signature file's symbols are its `.fs` file's.
fn is_fsharp_source(item: &str) -> bool {
    crate::paths::has_extension(Path::new(item), &["fs"])
}

/// Recursively find `.cs` and `.fs` files under a directory.
pub(crate) fn find_source_files(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    collect_files(dir, is_source_file, &mut files);
    files
}

/// Check whether the path has a `.cs` or `.fs` extension, in any casing —
/// Windows filesystems are case-insensitive, so `Program.CS` is a C# file.
fn is_source_file(path: &Path) -> bool {
    crate::paths::has_extension(path, &["cs", "fs"])
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── is_source_file ──

    /// Windows filesystems are case-insensitive — `Program.CS` is the same
    /// file as `Program.cs` and must not vanish from workspace symbols.
    #[test]
    fn is_source_file_matches_extensions_case_insensitively() {
        assert!(is_source_file(Path::new("A.CS")));
        assert!(is_source_file(Path::new("B.Fs")));
        assert!(!is_source_file(Path::new("C.txt")));
    }

    #[test]
    fn is_source_file_cs() {
        assert!(is_source_file(Path::new("Program.cs")));
    }

    #[test]
    fn is_source_file_fs() {
        assert!(is_source_file(Path::new("Module.fs")));
    }

    #[test]
    fn is_source_file_txt_rejected() {
        assert!(!is_source_file(Path::new("readme.txt")));
    }

    #[test]
    fn is_source_file_rs_rejected() {
        assert!(!is_source_file(Path::new("main.rs")));
    }

    // ── collect_source_files / find_source_files ──

    /// A temp directory holding an empty file at each relative path, parents created.
    fn tree_with(files: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for file in files {
            let path = tmp.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        tmp
    }

    /// The source files `collect_files` finds under `dir`.
    fn sources_under(dir: &Path) -> Vec<String> {
        let mut files = Vec::new();
        collect_files(dir, is_source_file, &mut files);
        files
    }

    #[test]
    fn find_source_files_returns_cs_and_fs_files() {
        let tmp = tree_with(&["Foo.cs", "Bar.fs", "readme.txt"]);
        let files = sources_under(tmp.path());
        assert_eq!(files.len(), 2, "must find exactly 2 source files");
        assert!(files.iter().any(|f| f.ends_with("Foo.cs")));
        assert!(files.iter().any(|f| f.ends_with("Bar.fs")));
    }

    #[test]
    fn collect_source_files_skips_bin_obj_directories() {
        // A .cs file inside bin/ and obj/ proves those directories are skipped.
        let tmp = tree_with(&["Main.cs", "bin/App.dll", "bin/Gen.cs", "obj/Build.cs"]);
        let files = sources_under(tmp.path());
        assert_eq!(files.len(), 1, "must skip bin/obj, got: {files:?}");
        assert!(files[0].ends_with("Main.cs"));
    }

    #[test]
    fn collect_source_files_skips_nonexistent_directory() {
        // Must not panic — simply returns nothing.
        let files = sources_under(Path::new("/nonexistent/path/that/does/not/exist"));
        assert!(matches!(files.as_slice(), []), "{files:?}");
    }

    #[test]
    fn collect_source_files_recurses_into_subdirs() {
        let tmp = tree_with(&["sub/Nested.cs", "Root.cs"]);
        let files = sources_under(tmp.path());
        assert_eq!(files.len(), 2, "must recurse into subdirs");
        assert!(files.iter().any(|f| f.ends_with("Nested.cs")));
        assert!(files.iter().any(|f| f.ends_with("Root.cs")));
    }

    #[test]
    fn only_fsharp_implementation_files_are_listed_from_compile_items() {
        assert!(is_fsharp_source("/w/Source/Main.fs"));
        assert!(is_fsharp_source("/w/Source/Main.FS"));
        assert!(!is_fsharp_source("/w/Source/Main.fsi"));
        assert!(!is_fsharp_source("/w/Source/Gen.cs"));
    }
}
