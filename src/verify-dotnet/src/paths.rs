//! Centralized path helpers for `sharplsp-verify-dotnet`, delegating to
//! `lspkit::path`. Implements [SHARPLSP-ARCHITECTURE-PATHS] and
//! [VERIFY-INVARIANTS-PATHS].

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;

use crate::coverage::DotNetLanguage;

/// Read and deserialize a JSON manifest or report with path context.
///
/// # Errors
/// Returns an error if `path` cannot be read or contains invalid JSON.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))
}

/// Resolve `raw` against `base` and normalize through `lspkit::path`.
#[must_use]
pub fn resolve_normalized(raw: &str, base: Option<&Path>) -> PathBuf {
    let resolved = lspkit::path::resolve_against(raw, base);
    lspkit::path::normalize_path(&resolved)
}

/// Normalize `path` to a UTF-8 string using `lspkit::path`.
#[must_use]
pub fn normalize_string(path: &Path) -> String {
    lspkit::path::normalize_path(path)
        .to_string_lossy()
        .into_owned()
}

/// Parent directory of `path`, when non-empty.
#[must_use]
pub fn parent_dir(path: &Path) -> Option<&Path> {
    path.parent().filter(|dir| !dir.as_os_str().is_empty())
}

/// Case-insensitive file extension check (without leading dot).
#[must_use]
pub fn has_extension(path: &Path, expected: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|actual| {
            expected
                .iter()
                .any(|want| actual.eq_ignore_ascii_case(want))
        })
}

/// Case-insensitive file name check.
#[must_use]
pub fn has_file_name(path: &Path, expected: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
}

/// Infer `.NET` source language (F# or C#) from a file path extension.
#[must_use]
pub fn dotnet_language_of(path: &Path) -> Option<DotNetLanguage> {
    if has_extension(path, &["fs", "fsi", "fsx", "fsproj"]) {
        Some(DotNetLanguage::FSharp)
    } else if has_extension(path, &["cs", "csx", "csproj"]) {
        Some(DotNetLanguage::CSharp)
    } else {
        None
    }
}
