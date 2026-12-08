//! `sharplsp/loadProgress`: each project's load step, forwarded to the editor as
//! the compiler takes it, then one closing `ready` or `failed` per language. The
//! editor's progress bar and per-project spinners follow these alone.
//! Implements [PERF-PROGRESSIVE-LOAD].

use std::sync::{Mutex, PoisonError};

use anyhow::Result;
use crossbeam_channel::Sender;
use lsp_server::{Message, Notification};
use serde_json::{Value, json};
use tracing::{debug, warn};

use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::LangId;

/// The editor-facing notification.
pub(crate) const METHOD: &str = "sharplsp/loadProgress";
/// The compiler's notification for one load step.
pub(crate) const SIDECAR_METHOD: &str = "workspace/progress";

/// One step as the compiler sends it: positional, like every IPC message.
#[derive(serde::Deserialize, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    /// `restoring` or `loaded`.
    pub(crate) phase: String,
    /// Absolute path of the project.
    pub(crate) project: String,
    /// Projects finished in this phase so far.
    pub(crate) done: u32,
    /// Projects in this phase.
    pub(crate) total: u32,
}

/// The name a compiler's language goes by on the wire.
pub(crate) fn language_name(sidecar: &SidecarManager) -> &'static str {
    match sidecar.language() {
        Some(LangId::FSharp) => "fsharp",
        _ => "csharp",
    }
}

/// The editor's form of `step` for `language` while `solution` loads.
pub(crate) fn params(step: &Step, language: &str, solution: Option<&str>) -> Value {
    json!({
        "solutionPath": solution,
        "language": language,
        "phase": step.phase,
        "project": step.project,
        "done": step.done,
        "total": step.total,
    })
}

/// What each language's compiler is opening now, by language name: a step is
/// stamped with ITS load, never with whatever the editor selected since.
static OPENING: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

/// Record that `sidecar` begins opening `target`.
pub(crate) fn opening(sidecar: &SidecarManager, target: &str) {
    let language = language_name(sidecar);
    let mut opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
    opening.retain(|(held, _)| *held != language);
    opening.push((language, target.to_owned()));
}

/// The target `language`'s compiler is opening, if any.
fn opened_by(language: &str) -> Option<String> {
    let opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
    opening
        .iter()
        .find(|(held, _)| *held == language)
        .map(|(_, target)| target.clone())
}

/// Forward one compiler step, decoded from its `payload`, stamped with the
/// solution that compiler is loading.
pub(crate) fn forward(payload: &[u8], language: &str, sender: &Sender<Message>) -> Result<()> {
    let step: Step = rmp_serde::from_slice(payload)?;
    debug!(language, phase = %step.phase, done = step.done, total = step.total, "Load step");
    send(
        params(&step, language, opened_by(language).as_deref()),
        sender,
    )
}

/// Close `sidecar`'s load of `solution`: `ready` when it opened, else `failed`.
pub(crate) fn finished(
    sidecar: &SidecarManager,
    solution: &str,
    opened: bool,
    sender: &Sender<Message>,
) {
    let params = json!({
        "solutionPath": solution,
        "language": language_name(sidecar),
        "phase": if opened { "ready" } else { "failed" },
    });
    if let Err(error) = send(params, sender) {
        warn!(%error, "Load completion not delivered");
    }
}

/// Send `params` to the editor.
fn send(params: Value, sender: &Sender<Message>) -> Result<()> {
    sender.send(Message::Notification(Notification::new(
        METHOD.to_owned(),
        params,
    )))?;
    Ok(())
}

#[cfg(test)]
#[path = "load_progress_tests.rs"]
mod tests;
