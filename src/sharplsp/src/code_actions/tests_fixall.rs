//! Unit tests for the fix-all mapping and resolve paths ([FIXALL], GitHub #577).

use super::fix_all::{fix_all_action_for, fix_all_data, source_fix_all_actions};
use super::wire::SidecarFixAllReq;
use super::*;

/// A fix-all-capable item: `UseImplicitType` across every scope.
fn implicit_type(id: i32, fix_key: Option<&str>, scopes: Option<&[&str]>) -> SidecarCodeActionItem {
    SidecarCodeActionItem {
        id,
        title: "use 'var' instead of explicit type".to_string(),
        kind: "refactor.rewrite".to_string(),
        is_preferred: true,
        reference: None,
        fix_key: fix_key.map(String::from),
        fix_all_scopes: scopes.map(|s| s.iter().copied().map(String::from).collect()),
    }
}

/// A fix-all-capable item adds exactly one `Fix all: <title>…` action, which
/// runs `sharplsp.fixAll` with the fix, its anchor and its scopes — never one
/// action per scope — and resolves to itself. [FIXALL-LSP] (GitHub #577)
#[test]
fn a_fixable_item_adds_one_fix_all_action_running_the_command() {
    let scopes = ["document", "project", "solution"];
    let item = implicit_type(3, Some("UseImplicitType"), Some(&scopes));
    let uri: Uri = "file:///w/Core/Inventory.cs".parse().unwrap();
    // A listed command would not parse as a code action. [FIXALL-LSP]
    let listed = serde_json::to_value(fix_all_action_for(&item, &uri)).unwrap();
    let action: CodeAction = serde_json::from_value(listed).unwrap();
    assert_eq!(action.title, "Fix all: use 'var' instead of explicit type…");
    assert_eq!(
        action.kind,
        Some(CodeActionKind::REFACTOR_REWRITE),
        "the fix-all keeps the fix's kind"
    );
    assert_eq!(
        action.is_preferred,
        Some(false),
        "a fix-all is never preferred"
    );
    assert!(
        action.edit.is_none() && action.data.is_none(),
        "the command computes the edit"
    );
    let command = action.command.as_ref().expect("the action runs a command");
    assert_eq!(command.command, "sharplsp.fixAll");
    assert_eq!(
        command.arguments,
        Some(vec![serde_json::json!({
            "uri": "file:///w/Core/Inventory.cs",
            "fixKey": "UseImplicitType",
            "title": "use 'var' instead of explicit type",
            "scopes": scopes,
        })]),
        "the argument carries the fix, its anchor and every supported scope"
    );
    assert!(command::is_fix_all_action(&action), "it resolves to itself");
    assert!(
        fix_all_data(&action).is_none(),
        "it never resolves as an edit"
    );
}

/// The `data.id` of every listed fix-all action.
fn fix_all_ids(actions: &[CodeActionOrCommand]) -> Vec<serde_json::Value> {
    actions
        .iter()
        .filter_map(|action| match action {
            CodeActionOrCommand::CodeAction(action) => action.data.clone(),
            CodeActionOrCommand::Command(_) => None,
        })
        .filter_map(|data| data.get("id").cloned())
        .collect()
}

/// Every on-save action carries a unique, fresh, positive `data.id`, and the
/// editors key actions by it: never a single-site fix's, and a requery mints
/// new ones. [FIXALL-LSP] (GitHub #577)
#[test]
fn on_save_actions_carry_unique_fresh_ids() {
    let host = &Host::default();
    let items = [
        implicit_type(3, Some("UseImplicitType"), Some(&["document"])),
        implicit_type(4, Some("AddBraces"), Some(&["document", "project"])),
    ];
    let uri: Uri = "file:///w/Core/Inventory.cs".parse().unwrap();
    let first = fix_all_ids(&source_fix_all_actions(host, &items, &uri));
    let unique: std::collections::HashSet<String> = first.iter().map(ToString::to_string).collect();
    assert_eq!(
        unique.len(),
        2,
        "each fix key's action has its own id: {first:?}"
    );
    assert!(
        first.iter().all(|id| id.as_i64().is_some_and(|n| n > 4)),
        "positive, and never a single-site fix's id: {first:?}"
    );
    let requeried = fix_all_ids(&source_fix_all_actions(host, &items, &uri));
    assert!(
        requeried.iter().all(|id| !first.contains(id)),
        "a requery mints fresh ids: {first:?} then {requeried:?}"
    );
}

/// A fix with no fix-all identity adds nothing — and a fix-all-capable fix
/// with no offered scopes adds nothing either. [FIXALL-SCOPES]
#[test]
fn fix_all_actions_are_added_only_for_capable_fixes_with_scopes() {
    let uri: Uri = "file:///w/Core/Inventory.cs".parse().unwrap();
    assert!(fix_all_action_for(&implicit_type(1, None, Some(&["document"])), &uri).is_none());
    assert!(fix_all_action_for(&implicit_type(2, Some("UseImplicitType"), None), &uri).is_none());
    assert!(
        fix_all_action_for(&implicit_type(2, Some("UseImplicitType"), Some(&[])), &uri).is_none()
    );
}

/// The `FixAllRequest` parses from the camelCase keys the listing wrote, and is
/// absent for a single-site action. [FIXALL-LSP]
#[test]
fn fix_all_data_parses_the_camel_case_request() {
    let action: CodeAction = serde_json::from_value(serde_json::json!({
        "title": "Fix all in document: use 'var' instead of explicit type",
        "kind": "refactor.rewrite",
        "data": {
            "fixAll": { "fixKey": "UseImplicitType", "scope": "document", "enforce": false },
            "uri": "file:///w/Core/Inventory.cs"
        }
    }))
    .unwrap();
    let fix_all = fix_all_data(&action).expect("the fix-all request parses");
    assert_eq!(fix_all.fix_key, "UseImplicitType");
    assert_eq!(fix_all.scope, "document");
    assert!(!fix_all.enforce);

    let single_site: CodeAction = serde_json::from_value(serde_json::json!({
        "title": "use 'var' instead of explicit type",
        "kind": "refactor.rewrite",
        "data": { "id": 7, "uri": "file:///w/Core/Inventory.cs" }
    }))
    .unwrap();
    assert!(fix_all_data(&single_site).is_none());
}

/// The fix-all request to the sidecar serializes as a positional `MessagePack`
/// `(file_path, fix_key, scope)` array, matching the sidecar's `FixAllRequest`
/// Key layout. [FIXALL-SCOPES]
#[test]
fn sidecar_fix_all_request_serializes_positionally() {
    let bytes = rmp_serde::to_vec(&SidecarFixAllReq {
        file_path: "/w/Core/Inventory.cs".to_string(),
        fix_key: "UseImplicitType".to_string(),
        scope: "solution".to_string(),
    })
    .unwrap();
    let decoded: Vec<String> = rmp_serde::from_slice(&bytes).unwrap();
    assert_eq!(
        decoded,
        ["/w/Core/Inventory.cs", "UseImplicitType", "solution"]
    );
}
