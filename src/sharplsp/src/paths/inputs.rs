//! Which native paths are compiler diagnostic inputs. [SHARPLSP-ARCHITECTURE-PATHS]

use std::path::Path;
use std::time::SystemTime;

use super::{has_extension, has_file_name};

/// Source and project diagnostics owned by the F# engine. [DIAG-CATEGORIES-COMPILER]
pub fn is_fsharp_diagnostic_input(path: impl AsRef<Path>) -> bool {
    has_extension(path, &["fs", "fsx", "fsi", "fsscript", "fsproj"])
}

/// Metadata that changes project graphs, analyzer policy, references or generated inputs.
pub fn diagnostic_requires_reload(path: &str) -> bool {
    has_extension(
        path,
        &["csproj", "fsproj", "sln", "slnx", "props", "targets"],
    ) || [
        ".editorconfig",
        "fsharplint.json",
        "project.assets.json",
        "global.json",
        // A restore input ([DIAG-RESTORE]); file names compare case-folded.
        "nuget.config",
    ]
    .into_iter()
    .any(|name| has_file_name(path, name))
}

/// Native inputs relevant to compiler errors or analyzer policy.
pub fn is_diagnostic_input(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    is_diagnostic_source(path)
        || diagnostic_requires_reload(&path.to_string_lossy())
        || has_file_name(path, "sharplsp.toml")
}

/// A path the native watcher saw change that is gone and is no input itself:
/// a directory moved or deleted in one operation, whose sources no event names
/// (GitHub #637). Build output never counts. [DIAG-LSP-REFRESH]
pub fn vanished_container(path: &Path) -> bool {
    container(path) && !path.exists()
}

/// A directory the native watcher saw arrive within `window`. Linux watches a
/// new directory only after it appears, so sources written into it at once
/// are never named: the inputs beneath it are found by walking it. Windows and
/// macOS also report an existing directory whenever a child changes; such a
/// directory was not created within `window` and is never walked — walking it
/// would re-send every closed source beneath it. [DIAG-LSP-REFRESH]
pub fn arrived_inputs(path: &Path, window: std::time::Duration) -> Vec<String> {
    let mut inputs = Vec::new();
    if container(path) && path.is_dir() && created_within(path, window) {
        crate::source_walk::collect_files(path, |file| is_diagnostic_input(file), &mut inputs);
    }
    inputs
}

/// Whether `path` was created less than `window` ago. A file system without
/// birth times counts as new: only Linux lacks them, and Linux never reports
/// an existing directory for a child's change.
fn created_within(path: &Path, window: std::time::Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.created())
        .map_or(true, |created| {
            created.elapsed().is_ok_and(|age| age < window)
        })
}

/// Whether `path` changed after `instant`: written, created, or (Unix) moved
/// in place, which keeps the write time but stamps the inode's change time.
/// Windows keeps both times of a file renamed into place, so only its write or
/// creation counts there. A removed or unreadable path counts as changed, as
/// does any path with no `instant` to compare. [DIAG-LSP-REFRESH] [DIAG-RESTORE]
pub fn changed_after(path: impl AsRef<Path>, instant: Option<SystemTime>) -> bool {
    let Some(instant) = instant else {
        return true;
    };
    std::fs::metadata(path).map_or(true, |metadata| {
        [
            metadata.modified().ok(),
            metadata.created().ok(),
            status_changed(&metadata),
        ]
        .into_iter()
        .flatten()
        .any(|time| time > instant)
    })
}

/// When the inode last changed: a rename or move stamps it.
#[cfg(unix)]
fn status_changed(metadata: &std::fs::Metadata) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let seconds = u64::try_from(metadata.ctime()).ok()?;
    let nanos = u32::try_from(metadata.ctime_nsec()).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::new(seconds, nanos))
}

/// Windows records no inode change time.
#[cfg(not(unix))]
const fn status_changed(_metadata: &std::fs::Metadata) -> Option<SystemTime> {
    None
}

/// Directories that never hold compiler inputs: build output, VCS metadata,
/// JS packages. Walks never enter them and their churn is never announced.
const UNWALKED: [&str; 4] = ["bin", "obj", ".git", "node_modules"];

/// Whether `directory` is one no walk enters.
pub fn is_unwalked_directory(directory: &Path) -> bool {
    UNWALKED.iter().any(|name| has_file_name(directory, name))
}

/// A path that is no input itself and lies in no unwalked directory.
fn container(path: &Path) -> bool {
    !is_diagnostic_input(path) && !path.ancestors().any(is_unwalked_directory)
}

/// Restore outputs reload without recursively restoring. [DIAG-RESTORE] [DIAG-LSP-REFRESH]
pub fn diagnostic_restore_output(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    diagnostic_requires_reload(&path.to_string_lossy()) && in_output_directory(path)
}

/// Generated outputs never become standalone compiler inputs. [DIAG-ARCHITECTURE-SCOPE]
pub fn is_diagnostic_source(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    has_extension(path, &["cs", "csx", "fs", "fsi", "fsx", "razor", "cshtml"])
        && !in_output_directory(path)
}

/// Whether an SDK `bin` or `obj` directory owns the path.
fn in_output_directory(path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|directory| has_file_name(directory, "obj") || has_file_name(directory, "bin"))
}

/// SDK-owned sources need metadata adoption; scripts retain their independent compiler contexts.
pub fn is_user_diagnostic_source(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    has_extension(path, &["cs", "fs", "fsi", "razor", "cshtml"]) && is_diagnostic_source(path)
}

/// Project and solution files: they define which projects a compiler loads.
pub fn is_project_graph_file(path: impl AsRef<Path>) -> bool {
    has_extension(path, &["csproj", "fsproj", "sln", "slnx"])
}

/// Whether `path` is `directory` or lies beneath it, compared as the host
/// compares every path. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn path_within(directory: &str, path: &str) -> bool {
    super::watch_key_contains(
        &super::comparison_key(directory),
        &super::comparison_key(path),
    )
}

/// Whether `path` names an existing directory, such as a folder workspace.
pub fn is_directory(path: &str) -> bool {
    Path::new(path).is_dir()
}

/// Whether `path` names an existing file or directory.
pub fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

/// The project directory whose SDK `bin` or `obj` output `path` is.
pub fn output_owner(path: &str) -> Option<String> {
    Path::new(path)
        .ancestors()
        .skip(1)
        .find(|directory| has_file_name(directory, "obj") || has_file_name(directory, "bin"))
        .and_then(Path::parent)
        .map(|owner| owner.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Containment compares whole path components, case-folded as every host
    /// path comparison is; a restore output belongs to the directory above its
    /// `obj` or `bin`.
    #[test]
    fn containment_and_output_ownership_follow_whole_components() {
        assert!(path_within("/repo/App", "/repo/App/Program.cs"));
        assert!(path_within("/repo/App/", "/repo/App"));
        assert!(!path_within("/repo/App", "/repo/AppTests/Program.cs"));
        assert!(!path_within("/repo/App/Program.cs", "/repo/App"));
        for (path, owner) in [
            (
                "/repo/App/obj/Debug/net10.0/App.nuget.g.props",
                Some("/repo/App"),
            ),
            ("/repo/App/obj/project.assets.json", Some("/repo/App")),
            ("/repo/App/App.csproj", None),
        ] {
            assert_eq!(output_owner(path).as_deref(), owner, "{path}");
        }
        assert!(is_project_graph_file("/repo/App/App.csproj"));
        assert!(is_project_graph_file("/repo/All.slnx"));
        assert!(!is_project_graph_file("/repo/Directory.Build.props"));
    }

    /// An inherited `nuget.config` is a restore input ([DIAG-RESTORE]): editing it
    /// reloads the compiler from any watch depth, and restores.
    #[test]
    fn nuget_configuration_reloads_the_compiler_at_every_scope() {
        for name in ["NuGet.Config", "nuget.config", "NuGet.config"] {
            let path = Path::new("repo").join(name);
            assert!(
                diagnostic_requires_reload(&path.to_string_lossy()),
                "{name} reloads"
            );
            assert!(
                super::super::diagnostic_input_in_scope(&path, false),
                "{name} counts at an inherited scope"
            );
            assert!(
                super::super::diagnostic_input_in_scope(&path, true),
                "{name} counts inside a project cone"
            );
            assert!(
                !diagnostic_restore_output(&path),
                "{name} is a restore input, never an output"
            );
        }
    }
}
