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
