//! `sharplsp/verify/addVerifiers`: enable verifiers in `sharplsp.toml` for the Add Formal
//! Verification wizard. Implements [VERIFY-UI-WIZARD], [VERIFY-CONFIG].
//!
//! The file is edited as a TOML document (`toml_edit`), so comments, ordering and every
//! other table survive, and the result is validated as a whole configuration before it is
//! written: the wizard can never leave a file the host refuses to load.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lsp_server::Request;
use serde::{Deserialize, Serialize};
use toml_edit::{Array, DocumentMut, Item, Value};

use crate::config::{CONFIG_FILE_NAME, find_config_file};
use crate::config_verify::VerifierId;

/// Request parameters.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddVerifiersParams {
    /// Workspace folder whose `sharplsp.toml` (or nearest ancestor's) is updated.
    pub workspace_root: PathBuf,
    /// Verifiers to enable, kept after any already listed.
    pub verifiers: Vec<VerifierId>,
}

/// Request result.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AddVerifiersResult {
    /// The `sharplsp.toml` written.
    pub config_path: PathBuf,
    /// Every verifier now listed in `[verify] verifiers`.
    pub verifiers: Vec<String>,
}

/// Decode, apply and encode one `sharplsp/verify/addVerifiers` request.
pub fn handle_request(req: Request) -> Result<serde_json::Value> {
    let params: AddVerifiersParams = serde_json::from_value(req.params)?;
    Ok(serde_json::to_value(add_verifiers(&params)?)?)
}

/// Enable `params.verifiers` in the workspace's `sharplsp.toml`, creating it if absent.
pub fn add_verifiers(params: &AddVerifiersParams) -> Result<AddVerifiersResult> {
    let config_path = find_config_file(&params.workspace_root)
        .unwrap_or_else(|| params.workspace_root.join(CONFIG_FILE_NAME));
    let original = read_existing(&config_path)?;
    let (text, verifiers) = with_verifiers(&original, &params.verifiers)?;
    crate::configuration::validate_file_text(&text)
        .with_context(|| format!("refusing to write {}", config_path.display()))?;
    std::fs::write(&config_path, text)
        .with_context(|| format!("write {}", config_path.display()))?;
    tracing::info!(path = %config_path.display(), count = verifiers.len(), "verifiers enabled");
    Ok(AddVerifiersResult {
        config_path,
        verifiers,
    })
}

/// The file's text, or empty when it does not exist yet.
fn read_existing(path: &Path) -> Result<String> {
    if !path.is_file() {
        return Ok(String::new());
    }
    std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
}

/// `source` with `added` appended to `[verify] verifiers` (no duplicates), and the
/// resulting list.
pub fn with_verifiers(source: &str, added: &[VerifierId]) -> Result<(String, Vec<String>)> {
    let mut doc: DocumentMut = source.parse().context("sharplsp.toml is not valid TOML")?;
    let verify = doc
        .entry("verify")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .context("`verify` must be a table")?;
    let list = verify
        .entry("verifiers")
        .or_insert_with(|| Item::Value(Value::Array(Array::new())))
        .as_array_mut()
        .context("`verify.verifiers` must be an array")?;
    for id in added {
        let name = verifier_name(*id)?;
        if !list.iter().any(|existing| existing.as_str() == Some(&name)) {
            list.push(name);
        }
    }
    let names = list
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::to_owned)
                .context("`verify.verifiers` entries must be strings")
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((doc.to_string(), names))
}

/// The id as `sharplsp.toml` spells it.
fn verifier_name(id: VerifierId) -> Result<String> {
    serde_json::to_value(id)?
        .as_str()
        .map(str::to_owned)
        .context("verifier ids serialize as strings")
}

#[cfg(test)]
#[path = "verify_config_edit_tests.rs"]
mod tests;
