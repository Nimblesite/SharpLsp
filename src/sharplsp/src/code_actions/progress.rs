//! The cancellable progress of long work, such as a fix-all or an installation, and the
//! edit a fix-all sends. Implements [FIXALL-LSP], [VERIFY-INSTALL-PROGRESS].

use std::collections::HashMap;

use anyhow::{Result, bail};
use crossbeam_channel::Sender;
use lsp_server::{Message, Notification};
use lspkit_server::CancellationToken;
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::host_state::Host;
use crate::signal::Signal;

/// The notification an editor sends when the user cancels a progress.
pub const PROGRESS_CANCEL: &str = "window/workDoneProgress/cancel";

/// Send a notification; a closed connection is logged, never fatal.
pub(crate) fn notify(sender: &Sender<Message>, method: &str, params: Value) {
    if let Err(error) = sender.send(Message::Notification(Notification::new(
        method.to_string(),
        params,
    ))) {
        warn!(%error, method, "notification not delivered");
    }
}

/// The running fix-alls. [SHARPLSP-ARCHITECTURE-STATE]
#[derive(Default)]
pub(crate) struct FixAlls {
    /// Live progresses by token, so the editor's cancel reaches the flow.
    progress: Signal<HashMap<String, CancellationToken>>,
    /// Progress tokens the host created so far.
    created: Signal<u64>,
    /// Fix-all actions listed so far.
    pub(super) listed: Signal<i32>,
}

/// Cancel the progress `params` names; `false` when it is not a fix-all's.
pub fn cancel(host: &Host, params: &Value) -> bool {
    let key = params
        .get("token")
        .map_or_else(String::new, Value::to_string);
    host.fix_all
        .progress
        .read(|live| live.get(&key).cloned())
        .map(|token| token.cancel())
        .is_some()
}

/// Send `edit` through `workspace/applyEdit` and refuse if the editor declines.
pub(crate) async fn apply_workspace_edit(
    host: &Host,
    sender: &Sender<Message>,
    label: &str,
    edit: &lsp_types::WorkspaceEdit,
) -> Result<()> {
    let applied = crate::client_requests::ask(
        host,
        sender,
        "workspace/applyEdit",
        json!({"label": label, "edit": edit}),
    )
    .await?;
    if applied.get("applied").and_then(Value::as_bool) != Some(true) {
        bail!(
            "the editor did not apply the edit: {}",
            applied
                .get("failureReason")
                .and_then(Value::as_str)
                .unwrap_or("no reason given")
        );
    }
    Ok(())
}

/// A cancellable `$/progress` for one computation; with no token the flow is
/// still cancellable by nothing and runs to completion.
pub(crate) struct Progress {
    /// The progress token, when the editor shows progress.
    token: Option<Value>,
    /// Cancelled when the user cancels the progress.
    cancel: CancellationToken,
}

impl Progress {
    /// Start progress on the editor's token, or one the host creates.
    pub(crate) async fn begin(
        host: &Host,
        sender: &Sender<Message>,
        params: &Value,
        title: &str,
        message: &str,
    ) -> Self {
        let given = params.get("workDoneToken").filter(|t| !t.is_null());
        let token = match given.cloned() {
            Some(token) => Some(token),
            None => created(host, sender).await,
        };
        let begin =
            json!({"kind": "begin", "title": title, "cancellable": true, "message": message});
        Self::started(host, sender, token, &begin)
    }

    /// Start progress the host creates whose [`Self::report`] says how much is done.
    pub(crate) async fn counted(
        host: &Host,
        sender: &Sender<Message>,
        title: &str,
        message: &str,
    ) -> Self {
        let token = created(host, sender).await;
        let begin = json!({
            "kind": "begin", "title": title, "cancellable": true, "message": message,
            "percentage": 0,
        });
        Self::started(host, sender, token, &begin)
    }

    /// Show `begin` on `token` and listen for its cancellation.
    fn started(host: &Host, sender: &Sender<Message>, token: Option<Value>, begin: &Value) -> Self {
        let cancel = CancellationToken::new();
        if let Some(token) = &token {
            let live = (token.to_string(), cancel.clone());
            drop(
                host.fix_all
                    .progress
                    .update(|held| held.insert(live.0, live.1)),
            );
            notify(
                sender,
                "$/progress",
                json!({"token": token, "value": begin}),
            );
        }
        Self { token, cancel }
    }

    /// The token cancelled when the editor sends `window/workDoneProgress/cancel`.
    pub(crate) fn cancel(&self) -> &CancellationToken {
        &self.cancel
    }

    /// Say what is happening now, and how much of all is done.
    pub(crate) fn report(&self, sender: &Sender<Message>, message: &str, percentage: u64) {
        if let Some(token) = &self.token {
            let report = json!({"kind": "report", "message": message, "percentage": percentage});
            notify(
                sender,
                "$/progress",
                json!({"token": token, "value": report}),
            );
        }
    }

    /// End the progress and stop listening for its cancellation.
    pub(crate) fn end(&self, host: &Host, sender: &Sender<Message>) {
        if let Some(token) = &self.token {
            let key = token.to_string();
            drop(host.fix_all.progress.update(|live| live.remove(&key)));
            notify(
                sender,
                "$/progress",
                json!({"token": token, "value": {"kind": "end"}}),
            );
        }
    }
}

/// How long the editor may take to accept a progress: work never waits for a display.
const ACCEPT: std::time::Duration = std::time::Duration::from_secs(5);

/// A server-created progress token, when the editor accepts one.
async fn created(host: &Host, sender: &Sender<Message>) -> Option<Value> {
    let n = host.fix_all.created.advance();
    let token = json!(format!("sharplsp/progress/{n}"));
    let params = json!({"token": token});
    let asked = crate::client_requests::ask(host, sender, "window/workDoneProgress/create", params);
    let answer = tokio::time::timeout(ACCEPT, asked).await;
    match answer {
        Ok(Ok(_)) => Some(token),
        Ok(Err(error)) => {
            info!(%error, "work runs without progress");
            None
        }
        Err(_elapsed) => {
            info!("work runs without progress: the editor did not answer");
            None
        }
    }
}
