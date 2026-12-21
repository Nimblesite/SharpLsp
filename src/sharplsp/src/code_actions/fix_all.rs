//! Fix-all actions and their resolution ([FIXALL-LSP], [FIXALL-SCOPES], GitHub
//! #577): the one `Fix all: <title>…` action per fixable item, the on-save
//! `source.fixAll.sharplsp` actions, and the shared computation of one fix at
//! every occurrence of a scope.

use anyhow::Result;
use lsp_types::{CodeAction, CodeActionKind, CodeActionOrCommand, Uri, WorkspaceEdit};

use super::wire::{SidecarCodeActionItem, SidecarFixAllReq, SidecarWorkspaceEdit};
use super::{MISSING_ID, command, enforce, map_action_kind, map_workspace_edit, refused};
use crate::host_state::Host;
use crate::sidecar::manager::SidecarManager;

/// The `FixAllRequest` a fix-all action carries in its `data`, when it has one.
/// [FIXALL-LSP]
#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FixAllData {
    /// The fix's stable identity — Roslyn's `EquivalenceKey` on the C# side.
    pub(super) fix_key: String,
    /// The scope to fix at: document, project or solution.
    pub(super) scope: String,
    /// Whether the associated rules must also be written ([FIXALL-ENFORCE]).
    #[serde(default)]
    pub(super) enforce: bool,
}

/// The `FixAllRequest` of `action`'s `data`, when it carries one.
pub(super) fn fix_all_data(action: &CodeAction) -> Option<FixAllData> {
    action
        .data
        .as_ref()
        .and_then(|data| data.get("fixAll").cloned())
        .and_then(|fix_all| serde_json::from_value(fix_all).ok())
}

/// Resolve a fix-all action: the sidecar computes every occurrence of the fix
/// in the scope as one workspace edit. A failure is an LSP error carrying the
/// reason — never a silent no-op. [FIXALL-LSP] [REFACTOR-NEVER-SILENT]
pub(super) fn resolve_fix_all(
    request_id: &lsp_server::RequestId,
    runtime: &tokio::runtime::Runtime,
    sidecar: &SidecarManager,
    action: &CodeAction,
    fix_all: &FixAllData,
) -> Result<serde_json::Value> {
    let path = action
        .data
        .as_ref()
        .and_then(|data| data.get("uri"))
        .and_then(|uri| uri.as_str())
        .and_then(|raw| crate::paths::uri_to_path(raw).ok())
        .ok_or_else(|| refused(request_id, None, MISSING_ID.to_string()))?;
    let computed = runtime
        .block_on(compute_fix_all(sidecar, &path, fix_all, &action.title))
        .map_err(|error| refused(request_id, None, format!("{error:#}")))?;
    let final_edit = computed.edit;
    let mut resolved = action.clone();
    resolved.edit = Some(final_edit);
    Ok(serde_json::to_value(resolved)?)
}

/// The sidecar request for `fix_all` anchored at `path`.
pub(super) fn fix_all_request(path: &str, fix_all: &FixAllData) -> SidecarFixAllReq {
    SidecarFixAllReq {
        file_path: path.to_string(),
        fix_key: fix_all.fix_key.clone(),
        scope: fix_all.scope.clone(),
    }
}

/// One fix at every occurrence of its scope, with the rule edits when it
/// enforces, and how many occurrences in how many files it changes.
pub(super) struct FixAllEdit {
    /// The edit to apply.
    pub(super) edit: WorkspaceEdit,
    /// How many sites the fix changes.
    pub(super) occurrences: usize,
    /// How many files the fix changes.
    pub(super) files: usize,
}

/// Compute `fix_all` anchored at `path`; a refusal carries the sidecar's
/// reason. [FIXALL-LSP] [FIXALL-ENFORCE] [REFACTOR-NEVER-SILENT]
pub(super) async fn compute_fix_all(
    sidecar: &SidecarManager,
    path: &str,
    fix_all: &FixAllData,
    title: &str,
) -> Result<FixAllEdit> {
    let edit: SidecarWorkspaceEdit = crate::utils::ask_sidecar_strict(
        sidecar,
        "codeAction/fixAll",
        &fix_all_request(path, fix_all),
    )
    .await?;
    let occurrences = edit.document_changes.iter().map(|d| d.edits.len()).sum();
    let files = edit.document_changes.len();
    let base = map_workspace_edit(&edit)?;
    let edit = if fix_all.enforce {
        let (key, scope) = (&fix_all.fix_key, &fix_all.scope);
        enforce::apply_enforcement_for_file(&sidecar.host().vfs, path, key, scope, title, base)?
    } else {
        base
    };
    Ok(FixAllEdit {
        edit,
        occurrences,
        files,
    })
}

/// Whether `kind` contains `source.fixAll.sharplsp` under the hierarchical
/// `CodeActionKind` rule: equal, or a prefix ending at a `.` (`source`,
/// `source.fixAll`). [FIXALL-LSP] (#643)
pub(super) fn contains_fix_all(kind: &str) -> bool {
    "source.fixAll.sharplsp"
        .strip_prefix(kind)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        && !kind.is_empty()
}

/// `source.fixAll.sharplsp` actions for `codeActionsOnSave`: document scope,
/// never writes rules (`enforce: false`), one per fix key — the sidecars list a
/// fix per occurrence, and each document-wide action would otherwise run once
/// per occurrence on every save. [FIXALL-LSP]
pub(super) fn source_fix_all_actions(
    host: &Host,
    items: &[SidecarCodeActionItem],
    doc_uri: &Uri,
) -> Vec<CodeActionOrCommand> {
    let mut seen = std::collections::HashSet::new();
    items
        .iter()
        .filter(|item| {
            item.fix_all_scopes
                .as_deref()
                .is_some_and(|s| s.iter().any(|scope| scope == "document"))
                && item.fix_key.as_deref().is_some_and(|key| seen.insert(key))
        })
        .map(|item| {
            let mut action = fix_all_action(host, item, "document", doc_uri);
            action.kind = Some(CodeActionKind::new("source.fixAll.sharplsp"));
            CodeActionOrCommand::CodeAction(action)
        })
        .collect()
}

/// The one `Fix all: <title>…` action of a fix-all-capable item: it runs
/// [`command::COMMAND`], which asks the scope among those the provider
/// supports, never one action per scope. [FIXALL-LSP] (GitHub #577)
pub(super) fn fix_all_action_for(
    item: &SidecarCodeActionItem,
    doc_uri: &Uri,
) -> Option<CodeActionOrCommand> {
    let (Some(fix_key), Some(scopes)) = (&item.fix_key, &item.fix_all_scopes) else {
        return None;
    };
    let arguments = command::FixAllArguments {
        uri: doc_uri.as_str().to_string(),
        fix_key: fix_key.clone(),
        title: item.title.clone(),
        scopes: scopes.clone(),
        scope: None,
        enforce: None,
    };
    let command = command::command(&arguments);
    (!scopes.is_empty()).then(|| {
        CodeActionOrCommand::CodeAction(CodeAction {
            title: command.title.clone(),
            kind: Some(map_action_kind(&item.kind)),
            is_preferred: Some(false),
            command: Some(command),
            ..CodeAction::default()
        })
    })
}

/// The first fix-all action's `data.id`: every listed action carries a unique,
/// fresh, positive id, and the host mints these far above the sidecars' own
/// counters, which start at 1. Resolve reads `fixAll` first, never this id.
const FIRST_FIX_ALL_ID: i32 = 1 << 30;

/// One `Fix all in <scope>: <title>` action. [FIXALL-LSP]
pub(super) fn fix_all_action(
    host: &Host,
    item: &SidecarCodeActionItem,
    scope: &str,
    doc_uri: &Uri,
) -> CodeAction {
    let id = host.fix_all.listed.update(|listed| {
        *listed = listed.wrapping_add(1);
        FIRST_FIX_ALL_ID.saturating_add(*listed)
    });
    CodeAction {
        title: format!("Fix all in {scope}: {}", item.title),
        kind: Some(map_action_kind(&item.kind)),
        is_preferred: Some(false),
        data: Some(serde_json::json!({
            "id": id,
            "fixAll": {
                "fixKey": item.fix_key,
                "scope": scope,
                "enforce": false,
            },
            "uri": doc_uri.as_str(),
        })),
        ..CodeAction::default()
    }
}
