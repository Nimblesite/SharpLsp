//! `sharplsp.fixAll` ([FIXALL-LSP]): the one `Fix all: <title>…` action runs this
//! command, which asks the scope and whether to enforce the fix's rules,
//! computes under cancellable progress, sends one annotated
//! `workspace/applyEdit`, re-checks the scope and reports what it fixed and
//! what remains — never silently. [REFACTOR-NEVER-SILENT]

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::Sender;
use lsp_server::{Message, Request, Response};
use lsp_types::{CodeAction, Command};
use serde_json::{Value, json};
use tracing::{info, warn};

use super::fix_all::{FixAllData, compute_fix_all, fix_all_request};
use super::progress::{Progress, apply_workspace_edit, notify};
use super::wire::SidecarWorkspaceEdit;
use super::{enforce, rules_generated};
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;

/// The command every `Fix all: <title>…` action runs.
pub const COMMAND: &str = "sharplsp.fixAll";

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
    /// Pre-selected scope from a rich client `QuickPick` ([FIXALL-VSCODE]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) scope: Option<String>,
    /// Pre-selected enforce choice from a rich client `QuickPick` ([FIXALL-VSCODE]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) enforce: Option<bool>,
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
    host: &Host,
    req: &Request,
    runtime: &tokio::runtime::Runtime,
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    sender: &Sender<Message>,
) -> bool {
    let ours = req.method == "workspace/executeCommand"
        && req.params.get("command").and_then(Value::as_str) == Some(COMMAND);
    if ours {
        let (host, req, sender) = (host.clone(), req.clone(), sender.clone());
        let [csharp, fsharp] = sidecars.map(|s| s.map(Arc::clone));
        drop(runtime.spawn(async move {
            let outcome = run(&host, &req.params, [csharp, fsharp], &sender).await;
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
    host: &Host,
    params: &Value,
    [csharp, fsharp]: [Option<Arc<SidecarManager>>; 2],
    sender: &Sender<Message>,
) -> Result<Value> {
    let arguments = arguments(params)?;
    let path = crate::paths::uri_to_path(&arguments.uri)?;
    let fsharp_file = arguments
        .uri
        .parse()
        .ok()
        .and_then(|uri| crate::tree_sitter_parse::LangId::from_uri(&uri, &host.templates))
        == Some(crate::tree_sitter_parse::LangId::FSharp);
    let sidecar = if fsharp_file { fsharp } else { csharp }.ok_or_else(|| {
        anyhow!(
            "the {} language service is not running",
            if fsharp_file { "F#" } else { "C#" }
        )
    })?;
    let Some(scope) = choose_scope(host, sender, &arguments).await? else {
        return Ok(report(
            sender,
            3,
            "Fix all cancelled; nothing was changed",
            0,
            0,
            0,
        ));
    };
    let Some(enforce) = choose_enforce(host, sender, &arguments).await? else {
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
        host,
        sender,
        params,
        &format!("Fix all: {}", arguments.title),
        "Computing the fix",
    )
    .await;
    let computed = tokio::select! {
        computed = compute_fix_all(&sidecar, &path, &fix_all, &arguments.title) => Some(computed),
        () = progress.cancel().cancelled() => None,
    };
    progress.end(host, sender);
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
    apply_workspace_edit(host, sender, &label, &edit).await?;
    let rule = rule_of(&arguments.fix_key);
    let remaining = remaining(&sidecar, &path, &fix_all).await;
    let editor_config = fix_all
        .enforce
        .then(|| crate::paths::find_upward(std::path::Path::new(&path), ".editorconfig"))
        .flatten()
        .map(|p| p.to_string_lossy().into_owned());
    Ok(verdict(
        sender,
        &rule,
        (computed.occurrences, computed.files),
        remaining,
        editor_config.as_deref(),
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
    host: &Host,
    sender: &Sender<Message>,
    arguments: &FixAllArguments,
) -> Result<Option<String>> {
    if let Some(chosen) = arguments.scope.as_deref() {
        if arguments.scopes.iter().any(|s| s == chosen) {
            return Ok(Some(chosen.to_owned()));
        }
        bail!("the scope '{chosen}' is not one this fix supports");
    }
    match arguments.scopes.as_slice() {
        [] => bail!("this fix supports no fix-all scope"),
        [only] => Ok(Some(only.clone())),
        scopes => {
            let labels: Vec<String> = scopes.iter().map(|s| capitalized(s)).collect();
            let message = format!("Fix all '{}' in:", arguments.title);
            Ok(pick(host, sender, &message, &labels)
                .await?
                .and_then(|i| scopes.get(i).cloned()))
        }
    }
}

/// Ask whether to enforce the fix's associated rules; a fix with none is fix-only.
async fn choose_enforce(
    host: &Host,
    sender: &Sender<Message>,
    arguments: &FixAllArguments,
) -> Result<Option<bool>> {
    let Some(association) = rules_generated::find_association(&arguments.fix_key) else {
        return Ok(Some(false));
    };
    if let Some(flag) = arguments.enforce {
        return Ok(Some(flag));
    }
    let ids: Vec<&str> = association
        .rules
        .iter()
        .map(|r| r.diagnosticId.as_str())
        .collect();
    let message = format!("Also enforce {}?", ids.join(", "));
    let choices = ["Fix only".to_string(), "Fix and enforce".to_string()];
    Ok(pick(host, sender, &message, &choices)
        .await?
        .map(|i| i == 1))
}

/// `window/showMessageRequest`: the index of the chosen action, `None` when dismissed.
async fn pick(
    host: &Host,
    sender: &Sender<Message>,
    message: &str,
    choices: &[String],
) -> Result<Option<usize>> {
    let actions: Vec<Value> = choices
        .iter()
        .map(|title| json!({"title": title}))
        .collect();
    let answer = crate::client_requests::ask(
        host,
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
    editor_config: Option<&str>,
) -> Value {
    let done = format!("Fixed {fixed} occurrences of {rule} in {files} files");
    let mut payload = match remaining {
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
    };
    if let (Some(path), Some(obj)) = (editor_config, payload.as_object_mut()) {
        let _prev = obj.insert("editorConfigPath".to_owned(), json!(path));
    }
    payload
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

#[cfg(test)]
mod tests;
