//! `sharplsp/verify/add`: give a C# or F# project its first proof in one system. The host
//! writes the starter, so every editor offers the same wizard for every system. Implements
//! [VERIFY-UI-WIZARD], [VERIFY-CONFIG].
//!
//! Systems are automatic until a `sharplsp.toml` lists some, and then only those run: one is
//! added to such a list and to nothing else, because starting a list would switch the
//! others off.
//!
//! The configuration is edited as a TOML document (`toml_edit`), so comments, ordering and
//! every other table survive, and the result is validated as a whole before anything is
//! written: the request leaves a configuration the host loads, or no change at all.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lsp_server::Request;
use serde::{Deserialize, Serialize};
use toml_edit::DocumentMut;

use crate::config::{CONFIG_FILE_NAME, find_config_file};
use crate::config_verify::VerifierId;
use crate::host_state::Host;
use crate::paths;
use crate::verifiers::starter::{Starter, starter};

/// The request this module answers.
pub const METHOD: &str = "sharplsp/verify/add";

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

/// Write the starter and see that its system runs, or change nothing.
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
    let existing = read_existing(&config_path)?;
    let listed = with_verifier(&existing, params.verifier)?;
    crate::configuration::validate_file_text(listed.as_ref().unwrap_or(&existing))
        .with_context(|| format!("refusing to write {}", config_path.display()))?;
    let starter = starter(params.verifier, &stem);
    let verify_file = folder.join(&starter.verify);
    let mut written = Written::default();
    if !verify_file.is_file() {
        written.starter(&folder, &starter)?;
    }
    if let Some(text) = listed {
        std::fs::write(&config_path, text)
            .with_context(|| format!("write {}", config_path.display()))?;
    }
    let created = written.keep();
    tracing::info!(
        verifier = params.verifier.name(),
        files = created.len(),
        "proof added"
    );
    // A project laid out in its author's own way may keep its proofs elsewhere.
    let proof = Some(folder.join(&starter.open)).filter(|proof| proof.is_file());
    Ok(AddResult {
        open_file: proof.unwrap_or_else(|| verify_file.clone()),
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

/// `source` with `added` in its `[verify] verifiers`, or `None` when it runs without a change:
/// it is listed, or nothing is and every system is automatic.
pub fn with_verifier(source: &str, added: VerifierId) -> Result<Option<String>> {
    let mut doc: DocumentMut = source.parse().context("sharplsp.toml is not valid TOML")?;
    let Some(verify) = doc.get_mut("verify") else {
        return Ok(None);
    };
    let verify = verify
        .as_table_like_mut()
        .context("`verify` must be a table")?;
    let Some(list) = verify.get_mut("verifiers") else {
        return Ok(None);
    };
    let list = list
        .as_array_mut()
        .context("`verify.verifiers` must be an array")?;
    let names: Option<Vec<_>> = list.iter().map(toml_edit::Value::as_str).collect();
    let names = names.context("`verify.verifiers` entries must be strings")?;
    if names.is_empty() || names.contains(&added.name()) {
        return Ok(None);
    }
    list.push(added.name());
    Ok(Some(doc.to_string()))
}

#[cfg(test)]
#[path = "verify_add_tests.rs"]
mod tests;
