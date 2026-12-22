//! The host's one path module: every conversion between a `file://` URI and a
//! native path, and every comparison or normalisation of a native path string.
//! Nothing outside this module converts, compares or normalises a path string.
//! Implements [SHARPLSP-ARCHITECTURE-PATHS].

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lsp_types::Uri;
use url::Url;

mod cone;
mod family;
mod inherited;
mod inputs;
mod nuget;
mod runtime;
pub use cone::cone_owner;
pub use family::family_siblings;
pub use inherited::{
    diagnostic_input_in_scope, diagnostic_watch_scopes, folder_project_files, holds_unknown_source,
    project_ambient_inputs,
};
pub use inputs::{
    arrived_inputs, diagnostic_requires_reload, diagnostic_restore_output, exists,
    is_diagnostic_input, is_diagnostic_source, is_directory, is_fsharp_diagnostic_input,
    is_project_graph_file, is_unwalked_directory, is_user_diagnostic_source, output_owner,
    path_within, vanished_container,
};
pub use nuget::{SourceLocation, nuget_config_chain, source_location};
pub use runtime::{beside_current_exe, has_name_suffix, has_stem, resolve_against, resolve_within};

/// Convert a `file://` URI string to a native filesystem path string.
///
/// Parses the URI (RFC 8089) rather than trimming the scheme, so Windows drive
/// letters and percent-encoding are handled correctly: `file:///C:/dir/f.cs` and
/// VS Code's percent-encoded `file:///c%3A/dir/f.cs` both become `C:\dir\f.cs`,
/// not `/C:/dir/f.cs`. A naive `strip_prefix("file://")` leaves the leading slash
/// and the raw `%3A`, producing a path Roslyn/FCS cannot resolve — so every
/// semantic feature returns nothing on Windows even once the sidecar transport is
/// up. Implements the correct conversion for [GitHub #110] and
/// [SHARPLSP-ARCHITECTURE-PATHS].
pub fn uri_to_path(uri: &str) -> Result<String> {
    let mut parsed = Url::parse(uri).with_context(|| format!("parse file URI: {uri}"))?;
    if parsed.scheme() != "file" {
        anyhow::bail!("expected a file:// URI, got scheme {:?}", parsed.scheme());
    }
    normalize_bare_drive_root(&mut parsed);
    match parsed.to_file_path() {
        Ok(path) => path.into_os_string().into_string().map_err(|lossy| {
            anyhow::anyhow!("file path is not valid UTF-8: {}", lossy.to_string_lossy())
        }),
        Err(()) => decoded_posix_path(&parsed),
    }
}

/// Repair a drive-root URI that omits the trailing slash (`file:///c:` or
/// `file:///c%3A`), a form some clients build by string concatenation. Without
/// the slash the url crate's `to_file_path` trips a debug assertion (aborting
/// the request thread in dev builds) and yields a drive-RELATIVE path (`c:`)
/// in release — whose meaning depends on the process's per-drive current
/// directory. Appending the root slash maps it to the drive root. [GitHub #110]
/// [SHARPLSP-ARCHITECTURE-PATHS]
fn normalize_bare_drive_root(parsed: &mut Url) {
    let path = parsed.path();
    let is_bare_drive = match path.as_bytes() {
        [b'/', drive, b':'] | [b'/', drive, b'%', b'3', b'a' | b'A'] => drive.is_ascii_alphabetic(),
        _ => false,
    };
    if is_bare_drive {
        let rooted = format!("{path}/");
        parsed.set_path(&rooted);
    }
}

/// Degraded conversion for `file://` URIs with no native path representation
/// (e.g. `file:///test/f.fs` on Windows, which has no drive letter). Such URIs
/// are still valid LSP document URIs, so a request naming one must not fail —
/// downstream consumers treat the resulting nonexistent path as "no semantic
/// result". Returns the percent-decoded POSIX-style URI path.
/// [SHARPLSP-ARCHITECTURE-PATHS]
fn decoded_posix_path(parsed: &Url) -> Result<String> {
    percent_encoding::percent_decode_str(parsed.path())
        .decode_utf8()
        .map(Cow::into_owned)
        .with_context(|| format!("file URI path is not valid UTF-8: {parsed}"))
}

/// Convert a native filesystem path to a `file://` URI string.
///
/// Inverse of [`uri_to_path`], via the same RFC 8089 builder. A native Windows
/// path becomes a valid URI: `C:\dir\f.cs` → `file:///C:/dir/f.cs` (forward
/// slashes, drive preserved, special characters percent-encoded), not
/// `file://C:\dir\f.cs`. The naive form fails to parse, so every sidecar-returned
/// navigation location (definition, references, rename, hierarchy) is silently
/// dropped on Windows and the request falls through to a null result. Requires an
/// absolute path, which sidecar file paths always are. Implements the correct
/// conversion for [GitHub #110] and [SHARPLSP-ARCHITECTURE-PATHS].
pub fn path_to_uri(path: &str) -> Result<String> {
    native_path_to_uri(Path::new(path))
}

/// Convert a native watcher path without string conversion outside this module.
pub fn native_path_to_uri(path: &Path) -> Result<String> {
    Url::from_file_path(path)
        .map(|url| url.to_string())
        .map_err(|()| {
            anyhow::anyhow!(
                "cannot form a file URI from a non-absolute path: {}",
                path.display()
            )
        })
}

/// Convert a native filesystem path to an LSP [`Uri`], via [`path_to_uri`].
/// Single shared conversion for every module that maps sidecar file paths
/// into client-facing URIs (locations, workspace edits, diagnostics).
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn path_to_lsp_uri(path: &str) -> Result<Uri> {
    path_to_uri(path)?
        .parse()
        .map_err(|err| anyhow::anyhow!("parse file URI for {path}: {err}"))
}

/// Resolve a native path to the canonical spelling of the file it names, when the
/// file exists on disk. The verbatim prefix `std::fs::canonicalize` adds is
/// stripped up front so the result compares directly against the plain paths
/// editors and sidecars supply. Implements [SE-LIVE-BUFFER] (GitHub #191) and
/// [SHARPLSP-ARCHITECTURE-PATHS].
pub fn canonical_path(path: &str) -> Option<String> {
    let canonical = std::fs::canonicalize(path).ok()?;
    Some(strip_verbatim(&canonical.to_string_lossy()).into_owned())
}

/// Resolve a document URI to the canonical spelling of its native path, when the
/// file exists on disk, via [`canonical_path`]. Implements [SE-LIVE-BUFFER]
/// (GitHub #191) and [SHARPLSP-ARCHITECTURE-PATHS].
pub fn canonical_native_path(uri: &Uri) -> Option<String> {
    canonical_path(&uri_to_path(uri.as_str()).ok()?)
}

/// Compare two native paths for equality. Windows verbatim (`\\?\`) prefixes
/// are ignored and the comparison is case-insensitive on Windows, where the
/// filesystem is too: editors lowercase the drive letter (`c:`) while
/// `std::fs::canonicalize` uppercases it (`\\?\C:`). NTFS ignores case across
/// Unicode, not only ASCII, so the fold is [`ntfs_upcase`] (GitHub #171).
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn native_paths_equal(left: &str, right: &str) -> bool {
    native_path_key(left) == native_path_key(right)
}

/// The key [`native_paths_equal`] compares: folded on Windows, exact elsewhere.
pub fn native_path_key(path: &str) -> String {
    if cfg!(windows) {
        comparison_key(path)
    } else {
        strip_verbatim(path).into_owned()
    }
}

/// Whether two native paths name the same file by the tier's rules.
/// Implements [SHARPLSP-ARCHITECTURE-PATHS].
pub fn same_native_path(left: &Path, right: &Path) -> bool {
    native_paths_equal(&left.to_string_lossy(), &right.to_string_lossy())
}

/// The key two file URIs naming one file share by the tier's native-path rules;
/// a URI that is no file path keys as itself. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn uri_key(uri: &str) -> String {
    uri_to_path(uri).map_or_else(|_| uri.to_owned(), |path| native_path_key(&path))
}

/// Match project names or native project paths against diagnostic scope globs.
pub fn project_glob_filter(
    patterns: &[String],
) -> Result<Option<globset::GlobSet>, globset::Error> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in patterns {
        let _ = builder.add(
            globset::GlobBuilder::new(pattern)
                .case_insensitive(true)
                .build()?,
        );
    }
    Ok(Some(builder.build()?))
}

/// Match names and native/workspace-relative paths. Implements [DIAG-CONFIG-PROJECT-FILTER].
pub fn project_matches_globs(
    filter: &globset::GlobSet,
    name: &str,
    path: &str,
    workspace: Option<&str>,
) -> bool {
    filter.is_match(name)
        || filter.is_match(slashed(path))
        || workspace.and_then(build_watch_root).is_some_and(|root| {
            let root = normalized_rename_path(&root.to_string_lossy());
            let path = normalized_rename_path(path);
            relative_to(Path::new(&path), Path::new(&root))
                .is_some_and(|relative| filter.is_match(slashed(&relative)))
        })
}

/// `text` folded the one way the host folds a path: [`ntfs_upcase`] per character.
/// [SHARPLSP-ARCHITECTURE-PATHS] (GitHub #171)
fn fold(text: &str) -> String {
    text.chars().map(ntfs_upcase).collect()
}

/// One character upcased the way NTFS's `$UpCase` table upcases it: one UTF-16
/// unit to one. A character whose uppercase is a single character in the Basic
/// Multilingual Plane becomes it (`ä` → `Ä`, `σ` → `Σ`); any other stays itself
/// — `ß`, whose uppercase is the two characters `SS`, and anything outside the
/// BMP, which a table of UTF-16 units never maps. This approximates the
/// volume's own table, which the OS fixes when it formats the volume.
/// [SHARPLSP-ARCHITECTURE-PATHS]
fn ntfs_upcase(character: char) -> char {
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) if character.len_utf16() == 1 && single.len_utf16() == 1 => single,
        _ => character,
    }
}

/// Strip the Windows verbatim prefix `std::fs::canonicalize` adds:
/// `\\?\C:\...` becomes `C:\...` and `\\?\UNC\server\share\...` becomes
/// `\\server\share\...`. A bare `\\?\` strip would leave the UNC form as
/// `UNC\server\share\...`, which can never equal the plain spelling — so
/// every network-share document would miss the VFS. [GitHub #110]
/// [SHARPLSP-ARCHITECTURE-PATHS]
fn strip_verbatim(path: &str) -> Cow<'_, str> {
    if let Some(unc_rest) = path.strip_prefix(r"\\?\UNC\") {
        return Cow::Owned(format!(r"\\{unc_rest}"));
    }
    Cow::Borrowed(path.strip_prefix(r"\\?\").unwrap_or(path))
}

/// Canonicalize a path into a stable cross-sidecar merge key: the canonical
/// spelling when the file exists, without the verbatim prefix, with forward
/// slashes, and case-folded on Windows. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn normalized_rename_path(path: &str) -> String {
    let canonical = canonical_path(path).unwrap_or_else(|| path.to_string());
    if cfg!(windows) {
        comparison_key(&canonical)
    } else {
        slashed(&strip_verbatim(&canonical))
    }
}

/// The extension of `path` without its dot, through the one path [`fold`]
/// (upper case); `None` when it has none. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn extension_key(path: impl AsRef<Path>) -> Option<String> {
    path.as_ref()
        .extension()
        .and_then(|extension| extension.to_str())
        .map(fold)
}

/// Whether `path` ends in one of `extensions` (no dot), in any casing: Windows
/// filesystems are case-insensitive, so `Program.CS` is a C# file.
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn has_extension(path: impl AsRef<Path>, extensions: &[&str]) -> bool {
    extension_key(path).is_some_and(|key| extensions.iter().any(|wanted| fold(wanted) == key))
}

/// Whether `marker`, an extension written with its dot (`.csproj`), is one of
/// `extensions` (no dot), in any casing. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn is_extension(marker: &str, extensions: &[&str]) -> bool {
    marker.strip_prefix('.').is_some_and(|extension| {
        extensions
            .iter()
            .any(|wanted| fold(wanted) == fold(extension))
    })
}

/// The last segment of `path`, when it is valid UTF-8. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn file_name_of(path: &Path) -> Option<&str> {
    path.file_name().and_then(|name| name.to_str())
}

/// The last segment of `path` without its extension. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn file_stem_of(path: impl AsRef<Path>) -> Option<String> {
    path.as_ref()
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
}

/// Whether the last segment of `path` is `name`, in any casing. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn has_file_name(path: impl AsRef<Path>, name: &str) -> bool {
    file_name_of(path.as_ref()).is_some_and(|actual| fold(actual) == fold(name))
}

/// The directory holding `path`; `None` for a root or a bare file name.
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn directory_of(path: impl AsRef<Path>) -> Option<PathBuf> {
    path.as_ref()
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// The first existing file `relative` names under `start` or one of its
/// ancestors, nearest first: how a label written relative to some project or
/// working directory is found from a file beneath it. Only plain relative
/// names count: an absolute, prefixed or `..` path never escapes those folders.
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn find_upward(start: &Path, relative: &str) -> Option<PathBuf> {
    let plain = Path::new(relative)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    plain
        .then_some(start)?
        .ancestors()
        .map(|directory| directory.join(relative))
        .find(|candidate| candidate.is_file())
}

/// The [`comparison_key`] of the directory holding `path`, as two spellings of
/// it compare; `None` for a root or a bare file name. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn directory_key(path: &str) -> Option<String> {
    directory_of(path).map(|directory| comparison_key(&directory.to_string_lossy()))
}

/// The directory to monitor for a discovery target. [TEST-REACTIVITY-BUILD]
fn build_watch_root(target: &str) -> Option<PathBuf> {
    let target = Path::new(target);
    let root = if has_extension(target, &["sln", "slnx", "slnf", "csproj", "fsproj"]) {
        directory_of(target)?
    } else {
        target.to_path_buf()
    };
    root.is_dir().then_some(root)
}

/// Distinct native watch roots, using the tier's canonical comparison rules.
pub fn build_watch_roots(targets: &[String]) -> Vec<PathBuf> {
    targets
        .iter()
        // Invalid selectors cannot broaden watching to unrelated parents. [DIAG-ARCHITECTURE-SCOPE]
        .filter(|target| Path::new(target).exists())
        .filter_map(|target| build_watch_root(target))
        .map(|root| (normalized_rename_path(&root.to_string_lossy()), root))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect()
}

/// Compiler source and project directories, including linked files outside the solution.
/// [DIAG-LSP-REFRESH] [SHARPLSP-ARCHITECTURE-PATHS]
pub fn diagnostic_watch_roots<'a>(inputs: impl IntoIterator<Item = &'a str>) -> Vec<PathBuf> {
    inputs
        .into_iter()
        .filter_map(directory_of)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Keep one native subscription for a directory and all of its descendants.
pub fn minimal_watch_roots(
    roots: impl IntoIterator<Item = PathBuf>,
) -> std::collections::BTreeMap<String, PathBuf> {
    let roots = roots
        .into_iter()
        .filter(|root| root.is_dir())
        .map(|root| (normalized_rename_path(&root.to_string_lossy()), root))
        .collect::<std::collections::BTreeMap<_, _>>();
    roots.into_iter().fold(
        std::collections::BTreeMap::<String, PathBuf>::new(),
        |mut minimal, (key, root)| {
            if !minimal
                .keys()
                .any(|parent| watch_key_contains(parent, &key))
            {
                let _previous = minimal.insert(key, root);
            }
            minimal
        },
    )
}

/// A directory prefix must end at a component boundary, including filesystem roots.
fn watch_key_contains(parent: &str, child: &str) -> bool {
    child == parent.trim_end_matches('/') || remainder_below(child, parent).is_some()
}

/// The remainder of the keyed `path` below the keyed directory `root`, with no
/// leading slash: only across a `/` boundary, so a sibling that merely shares a
/// name prefix (`packages-cache` beside `packages`) is not below it (GitHub #170).
fn remainder_below<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    path.strip_prefix(root.trim_end_matches('/'))?
        .strip_prefix('/')
}

/// Compiler outputs and `MSBuild`'s end-of-build file list, including custom output folders.
/// Reading these files never invalidates discovery. [TEST-REACTIVITY-BUILD]
pub fn is_build_output(path: &Path) -> bool {
    has_extension(path, &["dll", "exe"])
        || file_name_of(path).is_some_and(|name| fold(name).ends_with(".FILELISTABSOLUTE.TXT"))
}

/// `path` relative to `root`, when it lies beneath it. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn relative_to(path: &Path, root: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|relative| relative.to_string_lossy().into_owned())
}

/// The comparison-keyed remainder of `path` below directory `root`; `None` when
/// `path` is not beneath it. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn key_beneath(path: &str, root: &str) -> Option<String> {
    remainder_below(&comparison_key(path), &comparison_key(root)).map(str::to_owned)
}

/// `path` spelled with forward slashes. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

/// The one key two spellings of a path compare by: no verbatim prefix, forward
/// slashes, and the one path [`fold`], the NTFS upcase the VFS identity uses
/// (GitHub #171). The only case fold on a path in the host.
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn comparison_key(path: &str) -> String {
    fold(&slashed(&strip_verbatim(path)))
}

/// The canonical `PathBuf` of an existing `path`, as a visited-set key. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn canonical_buf(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// The real path a file that no longer exists had, resolved through the folder it was in.
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn real_path_of_missing(path: &Path) -> Option<PathBuf> {
    let folder = canonical_path(&directory_of(path)?.to_string_lossy())?;
    Some(PathBuf::from(folder).join(file_name_of(path)?))
}

/// The file name of the `stem` executable on this platform. [SHARPLSP-ARCHITECTURE-PATHS]
pub fn executable_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

/// The spellings a command resolves to on `PATH`. Windows accepts only `.exe`:
/// `CreateProcess` cannot launch `.cmd`/`.bat` shims or extensionless files, so
/// resolving to one would hide the working fallback layouts. [GitHub #167]
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn command_file_names(command: &str) -> Vec<String> {
    vec![executable_name(command)]
}

/// The first file on the `PATH` value `path_var` spelt as one of
/// [`command_file_names`], in `PATH` order; a directory never matches, and a
/// shim is skipped so a later entry or fallback layout can win. [GitHub #167]
/// [SIDECAR-STARTUP-RESOLUTION] [SHARPLSP-ARCHITECTURE-PATHS]
pub fn find_command(command: &str, path_var: &OsStr) -> Option<PathBuf> {
    let names = command_file_names(command);
    std::env::split_paths(path_var)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

/// Test-only fixtures shared by unit tests across modules that map between
/// native paths and `file://` URIs. Each OS produces a different absolute-path
/// shape (`C:\...` vs `/...`), and #110 shipped precisely because tests only
/// exercised the Unix shape — so tests must use the platform's real one.
#[cfg(test)]
pub mod test_paths {
    use std::ffi::OsString;
    use std::path::Path;

    use anyhow::{Context, Result};

    /// A platform-native absolute file path, as a sidecar would return it.
    pub const NATIVE_FILE: &str = if cfg!(windows) {
        r"C:\tmp\Foo.cs"
    } else {
        "/tmp/Foo.cs"
    };
    /// The exact `file://` URI for [`NATIVE_FILE`].
    pub const NATIVE_FILE_URI: &str = if cfg!(windows) {
        "file:///C:/tmp/Foo.cs"
    } else {
        "file:///tmp/Foo.cs"
    };

    /// A `PATH` value listing `dirs` in order, for PATH-resolution tests.
    pub fn path_var_of(dirs: &[&Path]) -> Result<OsString> {
        std::env::join_paths(dirs).context("join PATH entries")
    }
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
