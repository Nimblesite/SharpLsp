//! `sharplsp/verify/add`: give a C# or F# project its first proof in one system. The host
//! writes the starter and enables the system in `sharplsp.toml`, so every editor offers
//! the same wizard for every system. Implements [VERIFY-UI-WIZARD], [VERIFY-CONFIG].
//!
//! The configuration is edited as a TOML document (`toml_edit`), so comments, ordering and
//! every other table survive, and the result is validated as a whole before anything is
//! written: the request leaves a configuration the host loads, or no change at all.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lsp_server::Request;
use serde::{Deserialize, Serialize};
use toml_edit::{Array, DocumentMut, Item, Value};

use crate::config::{CONFIG_FILE_NAME, find_config_file};
use crate::config_verify::VerifierId;
use crate::host_state::Host;
use crate::paths;
use crate::verifiers::starter::{Starter, starter};

/// Request parameters.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddParams {
    /// Workspace folder whose `sharplsp.toml` (or nearest ancestor's) is updated.
    pub workspace_root: PathBuf,
    /// The `.fsproj` or `.csproj` that gets the proof.
    pub project_path: PathBuf,
    /// The system to prove it in.
    pub verifier: VerifierId,
}

/// Request result.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AddResult {
    /// The `sharplsp.toml` that enables the system.
    pub config_path: PathBuf,
    /// Every verifier now listed in `[verify] verifiers`.
    pub verifiers: Vec<String>,
    /// The file to verify.
    pub verify_file: PathBuf,
    /// The file to show the author.
    pub open_file: PathBuf,
    /// The starter files this request wrote; empty when the project already had a proof.
    pub created: Vec<PathBuf>,
}

/// Decode, apply and encode one request.
pub fn handle_request(host: &Host, req: Request) -> Result<serde_json::Value> {
    anyhow::ensure!(
        host.workspace_trusted.get(),
        "trust this workspace before adding a proof to it"
    );
    let params: AddParams = serde_json::from_value(req.params)?;
    Ok(serde_json::to_value(add(&params)?)?)
}

/// Write the starter and enable its system, or change nothing.
pub fn add(params: &AddParams) -> Result<AddResult> {
    let project = &params.project_path;
    anyhow::ensure!(
        project.is_file() && paths::has_extension(project, &["fsproj", "csproj"]),
        "{} is not a C# or F# project",
        project.display()
    );
    let folder = paths::directory_of(project).context("the project has no folder")?;
    let stem = paths::file_stem_of(project).context("the project has no name")?;
    let config_path = find_config_file(&params.workspace_root)
        .unwrap_or_else(|| params.workspace_root.join(CONFIG_FILE_NAME));
    let (text, verifiers) = with_verifier(&read_existing(&config_path)?, params.verifier)?;
    crate::configuration::validate_file_text(&text)
        .with_context(|| format!("refusing to write {}", config_path.display()))?;
    let starter = starter(params.verifier, &stem);
    let verify_file = folder.join(&starter.verify);
    let known = verify_file.is_file();
    let mut written = Written::default();
    if !known {
        written.starter(&folder, &starter)?;
    }
    std::fs::write(&config_path, text)
        .with_context(|| format!("write {}", config_path.display()))?;
    let created = written.keep();
    tracing::info!(
        verifier = params.verifier.name(),
        files = created.len(),
        "proof added"
    );
    Ok(AddResult {
        config_path,
        verifiers,
        open_file: if known {
            verify_file.clone()
        } else {
            folder.join(&starter.open)
        },
        verify_file,
        created,
    })
}

/// What a request has written so far, removed again unless it is kept.
#[derive(Debug, Default)]
struct Written {
    /// Files, in the order they were written.
    files: Vec<PathBuf>,
    /// Folders, outermost first.
    folders: Vec<PathBuf>,
}

impl Written {
    /// Write every file of `starter` under `folder`; one that exists stops the request.
    fn starter(&mut self, folder: &Path, starter: &Starter) -> Result<()> {
        for (relative, text) in &starter.files {
            let path = folder.join(relative);
            self.folder(&paths::directory_of(&path).context("a starter file has no folder")?)?;
            let mut file = std::fs::File::create_new(&path)
                .with_context(|| format!("cannot create {}", path.display()))?;
            self.files.push(path);
            file.write_all(text.as_bytes())?;
        }
        Ok(())
    }

    /// Create `folder` unless it exists.
    fn folder(&mut self, folder: &Path) -> Result<()> {
        if !folder.is_dir() {
            std::fs::create_dir(folder)
                .with_context(|| format!("cannot create {}", folder.display()))?;
            self.folders.push(folder.to_path_buf());
        }
        Ok(())
    }

    /// Keep everything, and say which files there are.
    fn keep(mut self) -> Vec<PathBuf> {
        self.folders.clear();
        std::mem::take(&mut self.files)
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        let files = self.files.iter().map(std::fs::remove_file);
        // A folder something else has since put a file in is not empty, and stays.
        let folders = self.folders.iter().rev().map(std::fs::remove_dir);
        for error in files.chain(folders).filter_map(Result::err) {
            tracing::warn!(%error, "an unfinished proof could not be removed");
        }
    }
}

/// The file's text, or empty when it does not exist yet.
fn read_existing(path: &Path) -> Result<String> {
    if !path.is_file() {
        return Ok(String::new());
    }
    std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
}

/// `source` with `added` in `[verify] verifiers`, once, and the resulting list.
pub fn with_verifier(source: &str, added: VerifierId) -> Result<(String, Vec<String>)> {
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
    if !list
        .iter()
        .any(|found| found.as_str() == Some(added.name()))
    {
        list.push(added.name());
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

#[cfg(test)]
#[path = "verify_add_tests.rs"]
mod tests;
