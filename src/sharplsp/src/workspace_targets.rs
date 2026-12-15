//! Targets `sharplsp/workspaceSymbols` accepts besides a solution: a single
//! project file, or a folder holding projects - what a workspace without a
//! solution discovers its tests from. Implements [SE-WORKSPACE-SYMBOLS-REQUEST].

use std::ops::ControlFlow;
use std::path::Path;

use crate::document_kind::Engine;
use crate::source_walk::{collect_files, visit_files};
use crate::templates::Templates;
use crate::workspace_symbols::is_dotnet_project_path;

/// Whether `target` names a solution file (`.sln` / `.slnx`), in any casing.
pub(crate) fn is_solution(target: &Path) -> bool {
    crate::paths::has_extension(target, &["sln", "slnx"])
}

/// The C# and F# projects a non-solution target stands for: the project file
/// itself, or every project under a folder, build output skipped, in path order.
pub(crate) fn projects_of(target: &Path) -> Vec<String> {
    if target.is_file() {
        let path = target.to_string_lossy().to_string();
        return if is_dotnet_project_path(&path) {
            vec![path]
        } else {
            Vec::new()
        };
    }
    let mut projects = Vec::new();
    collect_files(target, is_project_file, &mut projects);
    projects.sort();
    projects
}

/// Which compilers `target` needs, as (C#, F#): those with code in a solution or
/// project file's folder, or under a folder target (#662). Implements
/// [SIDECAR-LANGUAGE-GATE].
pub(crate) fn languages_of(target: &Path, templates: &Templates) -> (bool, bool) {
    let folder = if target.is_dir() {
        Some(target)
    } else {
        target.parent()
    };
    folder.map_or((false, false), |folder| languages_under(folder, templates))
}

/// Which compilers `solution` needs, as (C#, F#): the kinds of project it lists,
/// else the languages beside it, else under `root` (a solution in `build/`
/// listing `../src` projects), else both, as before the gate: a solution is
/// never left unloaded. A listed project outside the solution's folder starts
/// its compiler too. Implements [SIDECAR-LANGUAGE-GATE].
pub(crate) fn solution_languages(
    solution: &Path,
    root: Option<&Path>,
    templates: &Templates,
) -> (bool, bool) {
    std::iter::once(listed_languages(solution))
        .chain(
            std::iter::once(solution)
                .chain(root)
                .map(|target| languages_of(target, templates)),
        )
        .find(|&(csharp, fsharp)| csharp || fsharp)
        .unwrap_or((true, true))
}

/// The kinds of project a `.sln` or `.slnx` lists, as (C#, F#). Both formats
/// name each project by its path, so the file extension says which compiler
/// loads it. An unreadable solution lists nothing.
fn listed_languages(solution: &Path) -> (bool, bool) {
    std::fs::read_to_string(solution).map_or((false, false), |text| {
        let text = text.to_ascii_lowercase();
        (text.contains(".csproj"), text.contains(".fsproj"))
    })
}

/// Which compilers have code under `folder`, as (C#, F#): any project, source,
/// script or view of the language, build output skipped. The walk stops at the
/// first file of each. A compiler with no code here never starts eagerly
/// (#662). Implements [SIDECAR-LANGUAGE-GATE].
fn languages_under(folder: &Path, templates: &Templates) -> (bool, bool) {
    let (mut csharp, mut fsharp) = (false, false);
    visit_files(folder, &mut |path| {
        match Engine::of_file(path, templates) {
            Some(Engine::CSharp) => csharp = true,
            Some(Engine::FSharp) => fsharp = true,
            None => {}
        }
        if csharp && fsharp {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    (csharp, fsharp)
}

/// Whether `path` is a C# or F# project file, in any casing.
fn is_project_file(path: &Path) -> bool {
    is_dotnet_project_path(&path.to_string_lossy())
}

/// Whether a C# or F# project or a solution lies under `root`, build output
/// skipped. Implements [SHARPLSP-WORKSPACE-FOOTPRINT].
pub(crate) fn holds_dotnet(root: &Path) -> bool {
    holds_file(root, |path| is_project_file(path) || is_solution(path))
}

/// Whether a solution picker has a candidate instead of a project-only root.
/// [PERF-PROGRESSIVE-LOAD]
pub(crate) fn holds_solution(root: &Path) -> bool {
    holds_file(root, is_solution)
}

/// Stop the source walk at the first matching file.
fn holds_file(root: &Path, matches: impl Fn(&Path) -> bool) -> bool {
    let mut found = false;
    visit_files(root, &mut |path| {
        found = matches(path);
        if found {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_stands_for_every_project_under_it_but_not_build_output() {
        let root = tempfile::tempdir().unwrap();
        for project in [
            "App/App.csproj",
            "Tests/Tests.FSPROJ",
            "App/bin/Stale.csproj",
        ] {
            let path = root.path().join(project);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "<Project />").unwrap();
        }
        std::fs::write(root.path().join("App/readme.md"), "not a project").unwrap();

        let found: Vec<String> = projects_of(root.path())
            .iter()
            .map(|path| crate::paths::slashed(path))
            .collect();

        assert_eq!(found.len(), 2, "bin/ output is not a project: {found:?}");
        assert!(found[0].ends_with("App/App.csproj"), "{found:?}");
        assert!(
            found[1].ends_with("Tests/Tests.FSPROJ"),
            "any casing: {found:?}"
        );
    }

    #[test]
    fn a_project_file_stands_for_itself_and_a_solution_is_not_a_project_target() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("Lib.fsproj");
        std::fs::write(&project, "<Project />").unwrap();
        let notes = root.path().join("notes.txt");
        std::fs::write(&notes, "").unwrap();

        assert_eq!(
            projects_of(&project),
            vec![project.to_string_lossy().to_string()]
        );
        assert!(
            projects_of(&notes).is_empty(),
            "a non-project file stands for nothing"
        );
        assert!(is_solution(Path::new("/w/App.SLNX")) && is_solution(Path::new("a.sln")));
        assert!(!is_solution(&project), "a project is not a solution");
    }
}
