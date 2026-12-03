//! Walking a folder for the files a feature needs, build output skipped: the
//! workspace-symbol scan's sources and a folder target's projects.
//! Implements [SE-WORKSPACE-SYMBOLS-REQUEST] ("build output skipped").

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

/// Deepest nesting a walk descends. Far past any real source tree, it still
/// ends a link cycle the visited set cannot see.
const MAX_DEPTH: usize = 64;

/// Recursively collect the files `keep` accepts, skipping build output.
pub(crate) fn collect_files(dir: &Path, keep: fn(&Path) -> bool, files: &mut Vec<String>) {
    visit_files(dir, &mut |path| {
        if keep(path) {
            files.push(path.to_string_lossy().to_string());
        }
        ControlFlow::Continue(())
    });
}

/// Visit every file under `dir`, build output skipped, until `visit` breaks.
///
/// Each directory is walked once, by its canonical path. A junction or symlink
/// looping back to an ancestor — not exotic on Windows, where `node_modules`
/// mirrors and cloud-sync shims create them — made the walk descend the same tree
/// again and again, listing its files at every level and, with two such links,
/// never finishing (GitHub #169).
pub(crate) fn visit_files(dir: &Path, visit: &mut dyn FnMut(&Path) -> ControlFlow<()>) {
    // A `Break` only ends the walk early; either outcome is complete.
    let (ControlFlow::Break(()) | ControlFlow::Continue(())) =
        walk(dir, visit, &mut HashSet::new(), 0);
}

/// One directory of the walk, unless it was walked already or is too deep.
fn walk(
    dir: &Path,
    visit: &mut dyn FnMut(&Path) -> ControlFlow<()>,
    walked: &mut HashSet<PathBuf>,
    depth: usize,
) -> ControlFlow<()> {
    if depth > MAX_DEPTH || !first_visit(dir, walked) {
        return ControlFlow::Continue(());
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return ControlFlow::Continue(());
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if !path.is_dir() {
            visit(&path)?;
        } else if !crate::paths::is_unwalked_directory(&path) {
            walk(&path, visit, walked, depth + 1)?;
        }
    }
    ControlFlow::Continue(())
}

/// Record `dir` by its canonical path; false when that path was walked before,
/// or `dir` does not resolve at all.
fn first_visit(dir: &Path, walked: &mut HashSet<PathBuf>) -> bool {
    crate::paths::canonical_buf(dir).is_some_and(|canonical| walked.insert(canonical))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code — panics are the correct failure mode"
)]
mod tests {
    use super::*;

    /// Any file with an extension: the walk, not the filter, is under test.
    fn any_file(path: &Path) -> bool {
        path.extension().is_some()
    }

    /// `link` → `target` as a directory link: a symlink on Unix, a junction —
    /// which needs no privilege — on Windows.
    fn link_dir(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "mklink /J must create the junction");
        }
    }

    /// A link back to an ancestor, and a second link to one tree, are walked
    /// once each: every file is listed exactly once, from its real place
    /// (GitHub #169).
    #[test]
    fn a_link_cycle_or_a_second_link_to_a_tree_lists_each_file_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let shared = root.join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::write(root.join("Root.cs"), "").unwrap();
        std::fs::write(shared.join("Shared.fs"), "").unwrap();
        link_dir(root, &shared.join("loop"));
        link_dir(&shared, &root.join("alias"));

        let mut files = Vec::new();
        collect_files(root, any_file, &mut files);
        files.sort();

        assert_eq!(files.len(), 2, "each file once: {files:?}");
        assert!(files.iter().any(|file| file.ends_with("Root.cs")));
        assert_eq!(
            files
                .iter()
                .filter(|file| file.ends_with("Shared.fs"))
                .count(),
            1,
            "the shared tree is walked once, however many links reach it: {files:?}"
        );
    }
}
