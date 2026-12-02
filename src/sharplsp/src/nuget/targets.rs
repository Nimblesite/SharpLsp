//! Workspace enumeration for `NuGet` install targets.
//!
//! Walks a workspace root collecting every `.csproj`, `.fsproj`,
//! `Directory.Build.props`, and `Directory.Packages.props` — the full set of
//! files into which a `PackageReference` could legitimately be added.
//!
//! Also detects Central Package Management (CPM): the presence of a
//! `Directory.Packages.props` file with
//! `<ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally>`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tracing::debug;

use super::types::{NuGetTarget, TargetKind, TargetLanguage, TargetsResponse};

/// Maximum directory recursion depth when scanning for project files.
const MAX_DEPTH: usize = 12;

/// Directories that never contain a real project file.
const SKIP_DIRS: &[&str] = &[
    "bin",
    "obj",
    "node_modules",
    ".git",
    ".vs",
    ".idea",
    "target",
    "dist",
    "out",
    "artifacts",
    "packages",
];

/// Enumerate all `NuGet` install targets under a workspace root.
pub fn enumerate_targets(workspace_root: &str) -> Result<TargetsResponse> {
    let root = existing_root(workspace_root)?;
    let mut targets: Vec<NuGetTarget> = Vec::new();
    let mut cpm_file: Option<String> = None;
    walk(&root, &root, 0, &mut targets, &mut cpm_file)?;
    Ok(respond(workspace_root, targets, cpm_file))
}

/// Enumerate the install targets of the open solution: its project files
/// (`solution_projects`) and the nearest `Directory.Build.props` /
/// `Directory.Packages.props` `MSBuild` imports for each. Projects on disk that
/// the solution does not reference are never offered.
/// Implements [NUGET-REQUESTS-TARGET-ENUMERATE].
pub fn enumerate_solution_targets(
    workspace_root: &str,
    solution_projects: &[String],
) -> Result<TargetsResponse> {
    let root = existing_root(workspace_root)?;
    let mut targets: Vec<NuGetTarget> = Vec::new();
    let mut cpm_file: Option<String> = None;
    for path in solution_files(solution_projects).values() {
        classify_file(&root, path, &mut targets, &mut cpm_file);
    }
    Ok(respond(workspace_root, targets, cpm_file))
}

/// The solution's existing project files plus the props files `MSBuild`
/// imports for them, deduplicated by path identity.
fn solution_files(solution_projects: &[String]) -> BTreeMap<String, PathBuf> {
    solution_projects
        .iter()
        .map(PathBuf::from)
        .filter(|project| project.is_file())
        .flat_map(|project| {
            let build = find_nearest(&project, "Directory.Build.props");
            let packages = find_packages_props(&project);
            [Some(project), build, packages]
        })
        .flatten()
        .map(|path| (crate::paths::comparison_key(&path.to_string_lossy()), path))
        .collect()
}

/// The workspace root as a path, or an error when it is missing.
fn existing_root(workspace_root: &str) -> Result<PathBuf> {
    let root = PathBuf::from(workspace_root);
    if !root.exists() {
        anyhow::bail!("workspace root does not exist: {workspace_root}");
    }
    Ok(root)
}

/// Order the targets and detect CPM into the response.
fn respond(
    workspace_root: &str,
    mut targets: Vec<NuGetTarget>,
    cpm_file: Option<String>,
) -> TargetsResponse {
    // Stable ordering: projects first (alpha), then props files (alpha).
    targets.sort_by(|a, b| {
        use std::cmp::Ordering;
        match (a.kind, b.kind) {
            (TargetKind::Project, TargetKind::BuildProps) => Ordering::Less,
            (TargetKind::BuildProps, TargetKind::Project) => Ordering::Greater,
            _ => a.display_name.cmp(&b.display_name),
        }
    });

    let cpm_enabled = cpm_file
        .as_deref()
        .is_some_and(|p| detect_cpm(Path::new(p)).unwrap_or(false));

    let default_target_id = targets.first().map(|t| t.id.clone());

    debug!(
        "nuget/targets: {} targets in {workspace_root} (cpm={cpm_enabled})",
        targets.len()
    );

    TargetsResponse {
        targets,
        default_target_id,
        cpm_enabled,
        cpm_file,
    }
}

/// Recursive workspace walker (bounded depth + skip-list).
fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<NuGetTarget>,
    cpm_file: &mut Option<String>,
) -> Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }

    // Permission denied / transient — skip quietly.
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        if file_type.is_dir() {
            if should_skip_dir(&path) {
                continue;
            }
            walk(root, &path, depth + 1, out, cpm_file)?;
            continue;
        }

        if !file_type.is_file() {
            continue;
        }

        classify_file(root, &path, out, cpm_file);
    }
    Ok(())
}

/// Check whether a directory should be skipped during workspace scanning.
fn should_skip_dir(path: &Path) -> bool {
    crate::paths::file_name_of(path)
        .is_some_and(|name| name.starts_with('.') || SKIP_DIRS.contains(&name))
}

/// Classify a single file and push a target if it matches.
fn classify_file(
    root: &Path,
    path: &Path,
    out: &mut Vec<NuGetTarget>,
    cpm_file: &mut Option<String>,
) {
    let Some(file_name) = crate::paths::file_name_of(path) else {
        return;
    };

    let abs = path.to_string_lossy().to_string();

    if crate::paths::has_file_name(path, "Directory.Packages.props") {
        if cpm_file.is_none() {
            *cpm_file = Some(abs.clone());
        }
        out.push(build_props_target(root, path, file_name));
        return;
    }

    if crate::paths::has_file_name(path, "Directory.Build.props") {
        out.push(build_props_target(root, path, file_name));
        return;
    }

    if crate::paths::has_extension(path, &["csproj"]) {
        out.push(project_target(path, file_name, TargetLanguage::CSharp));
    } else if crate::paths::has_extension(path, &["fsproj"]) {
        out.push(project_target(path, file_name, TargetLanguage::FSharp));
    }
}

/// Build a project-kind `NuGetTarget` from a `.csproj`/`.fsproj` path.
fn project_target(path: &Path, file_name: &str, language: TargetLanguage) -> NuGetTarget {
    let abs = path.to_string_lossy().to_string();
    NuGetTarget {
        id: abs.clone(),
        kind: TargetKind::Project,
        display_name: file_name.to_string(),
        path: abs,
        language: Some(language),
        framework: Vec::new(),
    }
}

/// Build a props-kind `NuGetTarget` from a `Directory.Build.props` or similar.
fn build_props_target(root: &Path, path: &Path, file_name: &str) -> NuGetTarget {
    let abs = path.to_string_lossy().to_string();
    let rel = crate::paths::directory_of(path)
        .and_then(|directory| crate::paths::relative_to(&directory, root))
        .unwrap_or_default();
    let display = if rel.is_empty() {
        format!("{file_name} (solution root)")
    } else {
        format!("{file_name} ({rel})")
    };
    NuGetTarget {
        id: abs.clone(),
        kind: TargetKind::BuildProps,
        display_name: display,
        path: abs,
        language: None,
        framework: Vec::new(),
    }
}

/// Walk up from a project/file path looking for a sibling or ancestor
/// `Directory.Packages.props`. Returns the first one found.
///
/// Single source of truth for CPM props-file discovery, shared by the install,
/// consolidation, and unused-package flows.
pub fn find_packages_props(start: &Path) -> Option<PathBuf> {
    find_nearest(start, "Directory.Packages.props")
}

/// Walk up from `start` to the nearest sibling or ancestor named `file_name`:
/// the one `MSBuild` imports automatically.
pub(super) fn find_nearest(start: &Path, file_name: &str) -> Option<PathBuf> {
    let mut dir = start.parent()?.to_path_buf();
    loop {
        let candidate = dir.join(file_name);
        if candidate.exists() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Parse a `Directory.Packages.props` file for the CPM switch.
///
/// Text search is sufficient — the element is a single bool and any reasonable
/// props file has it as plain text (no expansions). We don't want a full XML
/// parser just for this.
fn detect_cpm(path: &Path) -> Result<bool> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    // Normalise whitespace to catch `<ManagePackageVersionsCentrally>true` with
    // any amount of internal whitespace.
    let normalized: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    Ok(
        normalized
            .contains("<ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally>"),
    )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code — panics are the correct failure mode"
)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write(dir: &Path, rel: &str, content: &str) {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    #[test]
    fn enumerates_csproj_fsproj_and_props() {
        let td = TempDir::new().unwrap();
        let root = td.path();
        write(root, "src/Foo/Foo.csproj", "<Project/>");
        write(root, "src/Bar/Bar.fsproj", "<Project/>");
        write(root, "Directory.Build.props", "<Project/>");
        write(root, "src/Directory.Packages.props", "<Project/>");
        write(root, "src/Foo/obj/project.assets.json", "{}"); // skipped
        write(root, "src/Foo/bin/Debug/Foo.dll", ""); // skipped

        let resp = enumerate_targets(root.to_str().unwrap()).unwrap();
        let kinds: Vec<_> = resp.targets.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds.iter().filter(|k| **k == TargetKind::Project).count(),
            2,
            "should find 2 projects"
        );
        assert_eq!(
            kinds
                .iter()
                .filter(|k| **k == TargetKind::BuildProps)
                .count(),
            2,
            "should find 2 props files"
        );
        // Default is first project (alpha order: Bar before Foo).
        assert!(resp.default_target_id.is_some());
    }

    #[test]
    fn detects_cpm_enabled() {
        let td = TempDir::new().unwrap();
        let root = td.path();
        write(root, "Foo.csproj", "<Project/>");
        write(
            root,
            "Directory.Packages.props",
            "<Project>\n  <PropertyGroup>\n    <ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally>\n  </PropertyGroup>\n</Project>",
        );

        let resp = enumerate_targets(root.to_str().unwrap()).unwrap();
        assert!(resp.cpm_enabled, "CPM should be detected");
        assert!(resp.cpm_file.is_some());
    }

    #[test]
    fn cpm_disabled_when_no_packages_props() {
        let td = TempDir::new().unwrap();
        let root = td.path();
        write(root, "Foo.csproj", "<Project/>");

        let resp = enumerate_targets(root.to_str().unwrap()).unwrap();
        assert!(!resp.cpm_enabled);
    }

    #[test]
    fn empty_workspace_returns_empty_targets() {
        let td = TempDir::new().unwrap();
        let resp = enumerate_targets(td.path().to_str().unwrap()).unwrap();
        assert!(resp.targets.is_empty());
        assert!(resp.default_target_id.is_none());
    }

    fn abs(root: &Path, parts: &[&str]) -> String {
        parts
            .iter()
            .fold(root.to_path_buf(), |dir, part| dir.join(part))
            .to_string_lossy()
            .to_string()
    }

    /// An NLog-shaped repo: the solution names two projects, while `examples/`
    /// holds projects (and their own props) that belong to no solution.
    /// Implements [NUGET-REQUESTS-TARGET-ENUMERATE].
    #[test]
    fn solution_targets_are_its_projects_and_the_props_msbuild_imports_for_them() {
        let td = TempDir::new().unwrap();
        let root = td.path();
        let cpm = "<Project><PropertyGroup><ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally></PropertyGroup></Project>";
        write(root, "Directory.Build.props", "<Project/>");
        write(root, "Directory.Packages.props", cpm);
        write(root, "src/NLog/NLog.csproj", "<Project/>");
        write(root, "tests/Directory.Build.props", "<Project/>");
        write(root, "tests/NLog.Tests/NLog.Tests.fsproj", "<Project/>");
        write(root, "examples/Directory.Build.props", "<Project/>");
        write(root, "examples/AppB/AppB.csproj", "<Project/>");
        let lib = abs(root, &["src", "NLog", "NLog.csproj"]);
        let tests = abs(root, &["tests", "NLog.Tests", "NLog.Tests.fsproj"]);
        let root_build = abs(root, &["Directory.Build.props"]);
        let tests_build = abs(root, &["tests", "Directory.Build.props"]);
        let root_packages = abs(root, &["Directory.Packages.props"]);

        let resp =
            enumerate_solution_targets(root.to_str().unwrap(), &[tests.clone(), lib.clone()])
                .unwrap();

        let paths: Vec<&str> = resp.targets.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                tests.as_str(),
                lib.as_str(),
                root_build.as_str(),
                tests_build.as_str(),
                root_packages.as_str()
            ],
            "only the solution's projects and the props MSBuild imports for them"
        );
        assert!(
            !paths.iter().any(|p| p.contains("examples")),
            "projects and props outside the solution are never offered"
        );
        let languages: Vec<_> = resp.targets.iter().map(|t| t.language).collect();
        assert_eq!(
            languages,
            vec![
                Some(TargetLanguage::FSharp),
                Some(TargetLanguage::CSharp),
                None,
                None,
                None
            ]
        );
        assert_eq!(resp.default_target_id.as_deref(), Some(tests.as_str()));
        assert!(
            resp.cpm_enabled,
            "CPM read from the solution's packages props"
        );
        assert_eq!(resp.cpm_file.as_deref(), Some(root_packages.as_str()));
    }
}
