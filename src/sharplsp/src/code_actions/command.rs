//! `sharplsp.fixAll` ([FIXALL-LSP]): the one `Fix all: <title>…` action runs this
//! command, which asks the scope and whether to enforce the fix's rules,
//! computes under cancellable progress, sends one annotated
//! `workspace/applyEdit`, re-checks the scope and reports what it fixed and
//! what remains — never silently. [REFACTOR-NEVER-SILENT]

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::Sender;
use lsp_server::{Message, Notification, Request, Response};
use lsp_types::{CodeAction, Command};
use lspkit_server::CancellationToken;
use serde_json::{Value, json};
use tracing::{info, warn};

use super::fix_all::{FixAllData, compute_fix_all, fix_all_request};
use super::wire::SidecarWorkspaceEdit;
use super::{enforce, rules_generated};
use crate::sidecar::manager::SidecarManager;
use crate::vfs::Vfs;

/// The command every `Fix all: <title>…` action runs.
pub const COMMAND: &str = "sharplsp.fixAll";

/// The notification an editor sends when the user cancels a progress.
pub const PROGRESS_CANCEL: &str = "window/workDoneProgress/cancel";

/// What the action hands the command: the fix, where it was offered, and the
/// scopes its provider supports.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FixAllArguments {
    /// The document the fix was offered in.
    pub(super) uri: String,
    /// The fix's stable identity.
    pub(super) fix_key: String,
    /// The single fix's title.
    pub(super) title: String,
    /// The scopes the fix's provider supports.
    pub(super) scopes: Vec<String>,
}

/// The command a `Fix all: <title>…` action carries.
pub(super) fn command(arguments: &FixAllArguments) -> Command {
    Command {
        title: format!("Fix all: {}…", arguments.title),
        command: COMMAND.to_string(),
        arguments: Some(vec![json!(arguments)]),
    }
}

/// Whether `action` runs this command (it resolves to itself).
pub(super) fn is_fix_all_action(action: &CodeAction) -> bool {
    action
        .command
        .as_ref()
        .is_some_and(|c| c.command == COMMAND)
}

/// Take a `workspace/executeCommand` for `sharplsp.fixAll` off the foreground
/// loop — the flow waits on the user — and answer it when the flow ends.
pub fn dispatch(
    req: &Request,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    vfs: &Arc<Vfs>,
    sender: &Sender<Message>,
) -> bool {
    let ours = req.method == "workspace/executeCommand"
        && req.params.get("command").and_then(Value::as_str) == Some(COMMAND);
    if ours {
        let (req, vfs, sender) = (req.clone(), Arc::clone(vfs), sender.clone());
        let [csharp, fsharp] = sidecars.map(|s| s.map(Arc::clone));
        drop(runtime.spawn(async move {
            let outcome = run(&req.params, [csharp, fsharp], &vfs, &sender).await;
            let response = match outcome {
                Ok(value) => Response::new_ok(req.id, value),
                Err(error) => {
                    warn!(command = COMMAND, error = %format_args!("{error:#}"), "fix all refused");
                    notify(
                        &sender,
                        "window/showMessage",
                        json!({"type": 1, "message": format!("Fix all: {error:#}")}),
                    );
                    Response::new_err(
                        req.id,
                        crate::error_code_i32(lsp_server::ErrorCode::RequestFailed),
                        format!("{error:#}"),
                    )
                }
            };
            if let Err(error) = sender.send(Message::Response(response)) {
                warn!(%error, "fix all answer not delivered");
            }
        }));
    }
    ours
}

/// The whole flow; `Ok` carries what it did, including a cancellation.
async fn run(
    params: &Value,
    [csharp, fsharp]: [Option<Arc<SidecarManager>>; 2],
    vfs: &Vfs,
    sender: &Sender<Message>,
) -> Result<Value> {
    let arguments = arguments(params)?;
    let path = crate::paths::uri_to_path(&arguments.uri)?;
    let fsharp_file = arguments
        .uri
        .parse()
        .ok()
        .and_then(|uri| crate::tree_sitter_parse::LangId::from_uri(&uri))
        == Some(crate::tree_sitter_parse::LangId::FSharp);
    let sidecar = if fsharp_file { fsharp } else { csharp }.ok_or_else(|| {
        anyhow!(
            "the {} language service is not running",
            if fsharp_file { "F#" } else { "C#" }
        )
    })?;
    let Some(scope) = choose_scope(sender, &arguments).await? else {
        return Ok(report(
            sender,
            3,
            "Fix all cancelled; nothing was changed",
            0,
            0,
            0,
        ));
    };
    let Some(enforce) = choose_enforce(sender, &arguments).await? else {
        return Ok(report(
            sender,
            3,
            "Fix all cancelled; nothing was changed",
            0,
            0,
            0,
        ));
    };
    let fix_all = FixAllData {
        fix_key: arguments.fix_key.clone(),
        scope,
        enforce,
    };
    let progress = Progress::begin(
        sender,
        params,
        &format!("Fix all: {}", arguments.title),
        "Computing the fix",
    )
    .await;
    let computed = tokio::select! {
        computed = compute_fix_all(&sidecar, vfs, &path, &fix_all, &arguments.title) => Some(computed),
        () = progress.cancel().cancelled() => None,
    };
    progress.end(sender);
    let Some(computed) = computed else {
        return Ok(report(
            sender,
            2,
            "Fix all cancelled; nothing was applied",
            0,
            0,
            0,
        ));
    };
    let computed = computed?;
    let edit = enforce::annotate_scope_edit(computed.edit, &fix_all.scope, &arguments.title);
    let label = format!("Fix all: {}", arguments.title);
    apply_workspace_edit(sender, &label, &edit).await?;
    let rule = rule_of(&arguments.fix_key);
    let remaining = remaining(&sidecar, &path, &fix_all).await;
    Ok(verdict(
        sender,
        &rule,
        (computed.occurrences, computed.files),
        remaining,
    ))
}

/// The command's one argument.
fn arguments(params: &Value) -> Result<FixAllArguments> {
    let argument = params
        .get("arguments")
        .and_then(Value::as_array)
        .and_then(|arguments| arguments.first())
        .context("sharplsp.fixAll needs one argument: { uri, fixKey, title, scopes }")?;
    serde_json::from_value(argument.clone())
        .context("sharplsp.fixAll: malformed { uri, fixKey, title, scopes } argument")
}

/// Ask the scope among the supported ones; one scope needs no question.
async fn choose_scope(
    sender: &Sender<Message>,
    arguments: &FixAllArguments,
) -> Result<Option<String>> {
    match arguments.scopes.as_slice() {
        [] => bail!("this fix supports no fix-all scope"),
        [only] => Ok(Some(only.clone())),
        scopes => {
            let labels: Vec<String> = scopes.iter().map(|s| capitalized(s)).collect();
            let message = format!("Fix all '{}' in:", arguments.title);
            Ok(pick(sender, &message, &labels)
                .await?
                .and_then(|i| scopes.get(i).cloned()))
        }
    }
}

/// Ask whether to enforce the fix's associated rules; a fix with none is fix-only.
async fn choose_enforce(
    sender: &Sender<Message>,
    arguments: &FixAllArguments,
) -> Result<Option<bool>> {
    let Some(association) = rules_generated::find_association(&arguments.fix_key) else {
        return Ok(Some(false));
    };
    let ids: Vec<&str> = association
        .rules
        .iter()
        .map(|r| r.diagnosticId.as_str())
        .collect();
    let message = format!("Also enforce {}?", ids.join(", "));
    let choices = ["Fix only".to_string(), "Fix and enforce".to_string()];
    Ok(pick(sender, &message, &choices).await?.map(|i| i == 1))
}

/// `window/showMessageRequest`: the index of the chosen action, `None` when dismissed.
async fn pick(
    sender: &Sender<Message>,
    message: &str,
    choices: &[String],
) -> Result<Option<usize>> {
    let actions: Vec<Value> = choices
        .iter()
        .map(|title| json!({"title": title}))
        .collect();
    let answer = crate::client_requests::ask(
        sender,
        "window/showMessageRequest",
        json!({"type": 3, "message": message, "actions": actions}),
    )
    .await?;
    let chosen = answer.get("title").and_then(Value::as_str);
    Ok(chosen.and_then(|title| choices.iter().position(|c| c == title)))
}

/// `scope` as a button label.
fn capitalized(scope: &str) -> String {
    let mut chars = scope.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The rule a report names: the fix's first associated rule, else the fix key.
fn rule_of(fix_key: &str) -> String {
    rules_generated::find_association(fix_key)
        .and_then(|a| a.rules.first().map(|r| r.diagnosticId.clone()))
        .unwrap_or_else(|| fix_key.to_string())
}

/// How long the editor's applied edits take to reach the sidecar, at most.
const SETTLE: Duration = Duration::from_millis(500);
/// How many times the re-check waits [`SETTLE`] for the edit to land.
const SETTLE_ATTEMPTS: usize = 20;

/// What the fix would still change in the scope once the applied edit lands.
async fn remaining(
    sidecar: &SidecarManager,
    path: &str,
    fix_all: &FixAllData,
) -> Result<SidecarWorkspaceEdit> {
    let request = fix_all_request(
        path,
        &FixAllData {
            enforce: false,
            ..fix_all.clone()
        },
    );
    let mut last = Err(anyhow!("never re-checked"));
    for _ in 0..SETTLE_ATTEMPTS {
        tokio::time::sleep(SETTLE).await;
        last = crate::utils::ask_sidecar_strict(sidecar, "codeAction/fixAll", &request).await;
        if !last
            .as_ref()
            .is_ok_and(|edit: &SidecarWorkspaceEdit| !edit.document_changes.is_empty())
        {
            break;
        }
    }
    last
}

/// Report the outcome: what remains is a warning listing where, and a re-check
/// the sidecar refuses (nothing left to fix) is stated with its reason.
fn verdict(
    sender: &Sender<Message>,
    rule: &str,
    (fixed, files): (usize, usize),
    remaining: Result<SidecarWorkspaceEdit>,
) -> Value {
    let done = format!("Fixed {fixed} occurrences of {rule} in {files} files");
    match remaining {
        Ok(left) if !left.document_changes.is_empty() => {
            let count: usize = left.document_changes.iter().map(|d| d.edits.len()).sum();
            let first: Vec<String> = left
                .document_changes
                .iter()
                .flat_map(|d| {
                    d.edits
                        .iter()
                        .map(move |e| format!("{}:{}", d.file_path, e.start_line + 1))
                })
                .take(3)
                .collect();
            report(
                sender,
                2,
                &format!("{done}; {count} remain: {}", first.join(", ")),
                fixed,
                files,
                count,
            )
        }
        Ok(_) => report(sender, 3, &format!("{done}; 0 remain"), fixed, files, 0),
        Err(reason) => report(
            sender,
            3,
            &format!("{done}; 0 remain ({reason:#})"),
            fixed,
            files,
            0,
        ),
    }
}

/// Show `message` and answer the command with it.
fn report(
    sender: &Sender<Message>,
    kind: u8,
    message: &str,
    fixed: usize,
    files: usize,
    remaining: usize,
) -> Value {
    info!(
        command = COMMAND,
        fixed, files, remaining, "fix all finished"
    );
    notify(
        sender,
        "window/showMessage",
        json!({"type": kind, "message": message}),
    );
    json!({"message": message, "fixed": fixed, "files": files, "remaining": remaining})
}

/// Send a notification; a closed connection is logged, never fatal.
fn notify(sender: &Sender<Message>, method: &str, params: Value) {
    if let Err(error) = sender.send(Message::Notification(Notification::new(
        method.to_string(),
        params,
    ))) {
        warn!(%error, method, "notification not delivered");
    }
}

/// Live fix-all progresses by token, so the editor's cancel reaches the flow.
static PROGRESS: LazyLock<Mutex<HashMap<String, CancellationToken>>> =
    LazyLock::new(Mutex::default);
/// The next server-created progress token's number.
static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Cancel the progress `params` names; `false` when it is not a fix-all's.
pub fn cancel(params: &Value) -> bool {
    let key = params
        .get("token")
        .map_or_else(String::new, Value::to_string);
    PROGRESS
        .lock()
        .ok()
        .and_then(|live| live.get(&key).cloned())
        .map(|token| token.cancel())
        .is_some()
}

/// Send `edit` through `workspace/applyEdit` and refuse if the editor declines.
pub(crate) async fn apply_workspace_edit(
    sender: &Sender<Message>,
    label: &str,
    edit: &lsp_types::WorkspaceEdit,
) -> Result<()> {
    let applied = crate::client_requests::ask(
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
        sender: &Sender<Message>,
        params: &Value,
        title: &str,
        message: &str,
    ) -> Self {
        let given = params
            .get("workDoneToken")
            .filter(|t| !t.is_null())
            .cloned();
        let token = match given {
            Some(token) => Some(token),
            None => created(sender).await,
        };
        let cancel = CancellationToken::new();
        if let Some(token) = &token {
            if let Ok(mut live) = PROGRESS.lock() {
                drop(live.insert(token.to_string(), cancel.clone()));
            }
            let begin =
                json!({"kind": "begin", "title": title, "cancellable": true, "message": message});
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

    /// End the progress and stop listening for its cancellation.
    pub(crate) fn end(&self, sender: &Sender<Message>) {
        if let Some(token) = &self.token {
            if let Ok(mut live) = PROGRESS.lock() {
                drop(live.remove(&token.to_string()));
            }
            notify(
                sender,
                "$/progress",
                json!({"token": token, "value": {"kind": "end"}}),
            );
        }
    }
}

/// A server-created progress token, when the editor accepts one.
async fn created(sender: &Sender<Message>) -> Option<Value> {
    let n = NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let token = json!(format!("sharplsp/fixAll/{n}"));
    crate::client_requests::ask(
        sender,
        "window/workDoneProgress/create",
        json!({"token": token}),
    )
    .await
    .inspect_err(|error| info!(%error, "fix all runs without progress"))
    .ok()
    .map(|_| token)
}

#[cfg(test)]
mod tests;
