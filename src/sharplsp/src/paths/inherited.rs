//! Canonical native scope for inherited analyzer/build inputs. [DIAG-LSP-REFRESH]
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::{
    diagnostic_requires_reload, has_file_name, is_diagnostic_input, minimal_watch_roots,
    normalized_rename_path,
};

/// Ancestor subscriptions are shallow and cannot replace recursive compiler roots.
pub fn diagnostic_watch_scopes(
    roots: impl IntoIterator<Item = PathBuf>,
) -> BTreeMap<(String, bool), PathBuf> {
    let recursive = minimal_watch_roots(roots);
    let inherited = inherited_roots(&recursive);
    recursive
        .into_iter()
        .map(|(key, root)| ((key, true), root))
        .chain(
            inherited
                .into_iter()
                .map(|(key, root)| ((key, false), root)),
        )
        .collect()
}

/// Watch shared ancestors once, excluding directories already covered recursively.
fn inherited_roots(roots: &BTreeMap<String, PathBuf>) -> BTreeMap<String, PathBuf> {
    roots
        .values()
        .flat_map(|root| root.ancestors().skip(1))
        .map(|root| {
            (
                normalized_rename_path(&root.to_string_lossy()),
                root.to_path_buf(),
            )
        })
        .filter(|(key, _)| {
            !roots
                .keys()
                .any(|root| super::watch_key_contains(root, key))
        })
        .collect()
}

/// Unrelated sources or sibling projects above the compiler cone never invalidate it.
pub fn diagnostic_input_in_scope(path: &Path, recursive: bool) -> bool {
    if recursive {
        return is_diagnostic_input(path);
    }
    INHERITED.into_iter().any(|name| has_file_name(path, name))
}

/// Configuration a project inherits from the directories above it.
pub(super) const INHERITED: [&str; 8] = [
    ".editorconfig",
    ".globalconfig",
    "fsharplint.json",
    "global.json",
    "Directory.Build.props",
    "Directory.Build.targets",
    "Directory.Packages.props",
    // A restore input ([DIAG-RESTORE]); file names compare case-folded.
    "nuget.config",
];

/// Every file outside its own sources that can change what a project in
/// `project_directory` compiles: configuration inherited from it and each
/// ancestor, and its restore assets. Most do not exist. [DIAG-LSP-REFRESH]
pub fn project_ambient_inputs(project_directory: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    project_directory
        .ancestors()
        .flat_map(|directory| INHERITED.map(|name| directory.join(name)))
        .chain([project_directory.join("obj").join("project.assets.json")])
}

/// Every configuration file that exists beside or above `projects`, whatever its
/// name, and the restore outputs in each `obj`. A project imports these by any
/// path, so only what is on disk tells what an open ran with. [DIAG-LSP-REFRESH]
pub fn project_configuration(projects: &[String]) -> Vec<PathBuf> {
    let directories: BTreeSet<_> = projects
        .iter()
        .flat_map(|project| Path::new(project).ancestors())
        .map(Path::to_path_buf)
        .chain(
            projects
                .iter()
                .map(|project| Path::new(project).join("obj")),
        )
        .collect();
    directories
        .iter()
        .filter_map(|directory| std::fs::read_dir(directory).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
        .filter(|path| {
            diagnostic_requires_reload(&path.to_string_lossy())
                && !super::is_project_graph_file(path)
        })
        .collect()
}

/// Project and solution files under a folder workspace, keyed by canonical
/// comparison key (`None` when `target` is not a directory). Skipping build
/// output, VCS metadata and JS packages lets a rescan detect a project created
/// or removed inside an already-existing subdirectory without walking the
/// workspace in a sidecar. [DIAG-LSP-REFRESH] (#694)
pub fn folder_project_files(target: &str) -> Option<BTreeMap<String, PathBuf>> {
    if !super::is_directory(target) {
        return None;
    }
    let mut projects = BTreeMap::new();
    crate::source_walk::visit_files(Path::new(target), &mut |path| {
        if super::is_project_graph_file(path) {
            let key = super::comparison_key(&path.to_string_lossy());
            let _previous = projects.insert(key, path.to_path_buf());
        }
        std::ops::ControlFlow::Continue(())
    });
    Some(projects)
}

/// Whether `directory` holds, at any depth, a diagnostic source `known` rejects:
/// what an SDK-style project compiles from a directory created beneath it, with
/// no project edit to announce it. Build output is never entered. [DIAG-LSP-REFRESH]
pub fn holds_unknown_source(directory: &Path, known: &dyn Fn(&Path) -> bool) -> bool {
    let mut unknown = false;
    if !super::is_unwalked_directory(directory) {
        crate::source_walk::visit_files(directory, &mut |path| {
            unknown = super::is_diagnostic_source(path) && !known(path);
            if unknown {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        });
    }
    unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_ancestor_scopes(parent: &Path, project: &Path, nested: &Path) {
        let scopes = diagnostic_watch_scopes([project.to_path_buf(), nested.to_path_buf()]);
        let key = |path: &Path| normalized_rename_path(&path.to_string_lossy());
        assert!(scopes.contains_key(&(key(project), true)));
        assert!(scopes.contains_key(&(key(parent), false)));
        assert!(!scopes.contains_key(&(key(project), false)));
        assert!(!scopes.contains_key(&(key(nested), true)));
    }

    #[test]
    fn ancestor_scopes_are_shallow_and_recursive_roots_are_minimal() -> anyhow::Result<()> {
        let parent = tempfile::tempdir()?;
        let project = parent.path().join("solution");
        let nested = project.join("project");
        std::fs::create_dir_all(&nested)?;
        assert_ancestor_scopes(parent.path(), &project, &nested);
        Ok(())
    }

    fn assert_scope_replacement(parent: &Path, nested: &Path) {
        let key = normalized_rename_path(&parent.to_string_lossy());
        let previous = diagnostic_watch_scopes([nested.to_path_buf()]);
        let current = diagnostic_watch_scopes([parent.to_path_buf()]);
        assert!(previous.contains_key(&(key.clone(), false)));
        assert!(!previous.contains_key(&(key.clone(), true)));
        assert!(current.contains_key(&(key.clone(), true)));
        assert!(!current.contains_key(&(key, false)));
    }

    #[test]
    fn selecting_an_ancestor_replaces_its_shallow_subscription() -> anyhow::Result<()> {
        let parent = tempfile::tempdir()?;
        let nested = parent.path().join("solution");
        std::fs::create_dir(&nested)?;
        assert_scope_replacement(parent.path(), &nested);
        Ok(())
    }

    #[test]
    fn shallow_inputs_accept_inherited_config_and_ignore_unrelated_sources() {
        for name in [
            "fsharplint.json",
            ".editorconfig",
            ".globalconfig",
            "Directory.Build.props",
            "global.json",
        ] {
            assert!(diagnostic_input_in_scope(Path::new(name), false));
            assert!(diagnostic_input_in_scope(Path::new(name), true));
        }
        for name in ["Unrelated.fs", "Sibling.csproj", "Other.json"] {
            assert!(!diagnostic_input_in_scope(Path::new(name), false));
        }
        assert!(diagnostic_input_in_scope(Path::new("Unrelated.fs"), true));
        assert!(diagnostic_input_in_scope(Path::new("Sibling.csproj"), true));
    }
}
