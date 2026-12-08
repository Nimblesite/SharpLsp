//! `sharplsp/loadProgress`: each project's load step, forwarded to the editor as
//! the compiler takes it, then one closing `ready` or `failed` per language. The
//! editor's progress bar and per-project spinners follow these alone.
//! Implements [PERF-PROGRESSIVE-LOAD].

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
    /// The solution, project or folder the open that took this step loads.
    pub(crate) target: String,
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

/// Forward one compiler step, decoded from its `payload`. The compiler names
/// the target of the open that took it, so a step that arrives after the editor
/// switched solutions is never relabelled as the new one's.
pub(crate) fn forward(payload: &[u8], language: &str, sender: &Sender<Message>) -> Result<()> {
    let step: Step = rmp_serde::from_slice(payload)?;
    debug!(language, phase = %step.phase, done = step.done, total = step.total, "Load step");
    let target = Some(step.target.as_str()).filter(|target| !target.is_empty());
    send(params(&step, language, target), sender)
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
