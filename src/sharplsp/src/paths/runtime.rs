//! Paths the .NET profiler adapter reads: launcher arguments resolved against a
//! process's working directory, apphost and runtimeconfig names, and the engine
//! beside this server. Implements [SHARPLSP-ARCHITECTURE-PATHS] for [PROF-DOTNET-PROCESSES].

use std::path::{Path, PathBuf};

/// `raw` resolved against `base` when it is relative and a base is known.
pub fn resolve_against(raw: impl AsRef<Path>, base: Option<&Path>) -> PathBuf {
    let path = raw.as_ref();
    match base {
        Some(base) if path.is_relative() => base.join(path),
        _ => path.to_path_buf(),
    }
}

/// Resolve `raw` against `root` only when the canonical target is an existing file
/// strictly inside canonical `root` (blocks `..`, absolute escapes, and symlink escapes).
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn resolve_within(root: &Path, raw: &str) -> Option<PathBuf> {
    let canonical_root = super::canonical_buf(root)?;
    let candidate = resolve_against(raw, Some(root));
    let canonical = super::canonical_buf(&candidate)?;
    let root_str = canonical_root.to_string_lossy();
    let target_str = canonical.to_string_lossy();
    (canonical.is_file() && super::path_within(&root_str, &target_str)).then_some(candidate)
}

/// Whether the last segment of `path` without its extension is `stem`, in any casing.
pub fn has_stem(path: impl AsRef<Path>, stem: &str) -> bool {
    super::file_stem_of(path).is_some_and(|actual| super::fold(&actual) == super::fold(stem))
}

/// Whether the last segment of `path` ends with `suffix`, in any casing.
pub fn has_name_suffix(path: &Path, suffix: &str) -> bool {
    super::file_name_of(path).is_some_and(|name| super::fold(name).ends_with(&super::fold(suffix)))
}

/// Where the `stem` executable sits beside this server binary, present or not.
pub fn beside_current_exe(stem: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    super::directory_of(exe).map(|dir| dir.join(super::executable_name(stem)))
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

/// The real path a file that no longer exists had, resolved through the folder it was in.
/// [SHARPLSP-ARCHITECTURE-PATHS]
pub fn real_path_of_missing(path: &Path) -> Option<PathBuf> {
    let folder = super::canonical_path(&super::directory_of(path)?.to_string_lossy())?;
    Some(PathBuf::from(folder).join(super::file_name_of(path)?))
}
