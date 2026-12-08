//! `sharplsp/loadProgress`: each project's load step, forwarded to the editor as
//! the compiler takes it, then one closing `ready` or `failed` per language. The
//! editor's progress bar and per-project spinners follow these alone.
//! Implements [PERF-PROGRESSIVE-LOAD].

use anyhow::Result;
#[cfg(test)]
use crossbeam_channel::Sender;
#[cfg(test)]
use lsp_server::Message;
use lsp_server::Notification;
use serde_json::{Value, json};
use tracing::{debug, warn};

use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::LangId;

#[path = "load_progress_model.rs"]
mod model;
use model::LoadProgressEvent as Step;

/// The editor-facing notification.
pub(crate) const METHOD: &str = "sharplsp/loadProgress";
/// The compiler's notification for one load step.
pub(crate) const SIDECAR_METHOD: &str = "workspace/progress";

tokio::task_local! {
    /// Editor request identity for the explicit open running in this task.
    static LOAD_ID: u64;
}

/// Correlate this open's progress without mutating other concurrent loads.
pub(crate) fn in_request<T>(
    load_id: u64,
    open: impl std::future::Future<Output = T>,
) -> impl std::future::Future<Output = T> {
    LOAD_ID.scope(load_id, open)
}

/// Zero denotes startup or an automatic reload without an editor request.
pub(crate) fn request_id() -> u64 {
    LOAD_ID.try_with(|id| *id).unwrap_or_default()
}

/// Attach the selecting editor's request id before a progress event is queued.
pub(crate) fn tagged(mut event: Notification, load_id: u64) -> Notification {
    if let Some(params) = event.params.as_object_mut().filter(|_| load_id != 0) {
        drop(params.insert("loadId".to_owned(), json!(load_id)));
    }
    event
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

/// Decode one compiler step from its `payload`. The compiler names
/// the target of the open that took it, so a step that arrives after the editor
/// switched solutions is never relabelled as the new one's.
pub(crate) fn project_step(payload: &[u8], language: &str) -> Result<Notification> {
    let step: Step = rmp_serde::from_slice(payload)?;
    let (done, total) = (u32::try_from(step.done)?, u32::try_from(step.total)?);
    debug!(language, phase = %step.phase, done, total, "Load step");
    let target = Some(step.target.as_str()).filter(|target| !target.is_empty());
    Ok(Notification::new(
        METHOD.to_owned(),
        params(&step, language, target),
    ))
}

#[cfg(test)]
fn forward(payload: &[u8], language: &str, sender: &Sender<Message>) -> Result<()> {
    sender.send(Message::Notification(project_step(payload, language)?))?;
    Ok(())
}

/// Close `sidecar`'s load of `solution`: `ready` when it opened, else `failed`.
pub(crate) fn finished(sidecar: &SidecarManager, solution: &str, opened: bool) {
    let params = json!({
        "solutionPath": solution,
        "language": language_name(sidecar),
        "phase": if opened { "ready" } else { "failed" },
    });
    let event = tagged(Notification::new(METHOD.to_owned(), params), request_id());
    if let Err(error) = sidecar.queue_load_progress(event) {
        warn!(%error, "Load completion not delivered");
    }
}

#[cfg(test)]
#[path = "load_progress_tests.rs"]
mod tests;
