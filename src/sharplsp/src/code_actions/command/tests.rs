//! Unit tests for the fix-all command's progress ([FIXALL-LSP]).

use super::*;
use crate::code_actions::progress::cancel;

/// The editor's token carries the progress; cancelling it reaches the flow
/// only while it runs; the scope labels are the buttons. [FIXALL-LSP]
#[test]
fn progress_on_the_editors_token_is_cancellable_while_it_runs() {
    let host = &Host::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (sender, receiver) = crossbeam_channel::unbounded();
    let params = json!({"workDoneToken": "editor-1"});
    let progress = runtime.block_on(Progress::begin(
        host,
        &sender,
        &params,
        "Fix all: Remove unused open",
        "Computing the fix",
    ));
    assert!(
        !cancel(host, &json!({"token": "someone-else"})),
        "a foreign token cancels nothing"
    );
    assert!(!progress.cancel().is_cancelled());
    assert!(cancel(host, &json!({"token": "editor-1"})));
    assert!(
        progress.cancel().is_cancelled(),
        "the flow sees the cancellation"
    );
    progress.end(host, &sender);
    assert!(
        !cancel(host, &json!({"token": "editor-1"})),
        "an ended progress is gone"
    );
    let sent: Vec<Value> = receiver
        .try_iter()
        .filter_map(|m| match m {
            Message::Notification(n) => Some(n.params),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent.len(),
        2,
        "begin and end only, no token created: {sent:?}"
    );
    assert_eq!(sent[0]["token"], "editor-1");
    assert_eq!(sent[0]["value"]["title"], "Fix all: Remove unused open");
    assert_eq!(sent[0]["value"]["cancellable"], true);
    assert_eq!(sent[1]["value"]["kind"], "end");
    assert_eq!(capitalized("solution"), "Solution");
    assert_eq!(capitalized(""), "");
}

/// Rich clients (`[FIXALL-VSCODE]`) pass pre-selected `scope` and `enforce`
/// values from their `QuickPick` so the host skips `window/showMessageRequest`,
/// refuses unsupported scopes, and includes `editorConfigPath` in its verdict.
#[test]
fn preselected_scope_and_enforce_skip_prompts_and_report_editorconfig() {
    let host = &Host::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (sender, receiver) = crossbeam_channel::unbounded();

    let parsed = arguments(&json!({
        "arguments": [{
            "uri": "file:///workspace/Program.fs",
            "fixKey": "SLSPF0102",
            "title": "Remove unused open",
            "scopes": ["document", "project", "solution"],
            "scope": "solution",
            "enforce": true
        }]
    }))
    .unwrap();
    assert_eq!(parsed.scope.as_deref(), Some("solution"));
    assert_eq!(parsed.enforce, Some(true));

    let scope = runtime
        .block_on(choose_scope(host, &sender, &parsed))
        .unwrap();
    assert_eq!(scope.as_deref(), Some("solution"));

    let enforce = runtime
        .block_on(choose_enforce(host, &sender, &parsed))
        .unwrap();
    assert_eq!(enforce, Some(true));
    assert!(
        receiver.try_iter().next().is_none(),
        "pre-selected scope and enforce must not emit window/showMessageRequest"
    );

    let unsupported = FixAllArguments {
        scope: Some("workspace".to_owned()),
        ..parsed.clone()
    };
    let error = runtime
        .block_on(choose_scope(host, &sender, &unsupported))
        .unwrap_err();
    assert!(error.to_string().contains("workspace"));

    let unassociated = FixAllArguments {
        fix_key: "UnassociatedFixKey".to_owned(),
        enforce: Some(true),
        ..parsed
    };
    let unassociated_enforce = runtime
        .block_on(choose_enforce(host, &sender, &unassociated))
        .unwrap();
    assert_eq!(
        unassociated_enforce,
        Some(false),
        "fixes without an associated rule never enforce .editorconfig"
    );

    let with_cfg = verdict(
        &sender,
        "SLSPF0102",
        (5, 2),
        Ok(SidecarWorkspaceEdit {
            document_changes: vec![],
        }),
        Some("/workspace/.editorconfig"),
    );
    assert_eq!(with_cfg["fixed"], 5);
    assert_eq!(with_cfg["files"], 2);
    assert_eq!(with_cfg["remaining"], 0);
    assert_eq!(with_cfg["editorConfigPath"], "/workspace/.editorconfig");

    let without_cfg = verdict(
        &sender,
        "SLSPF0102",
        (3, 1),
        Ok(SidecarWorkspaceEdit {
            document_changes: vec![],
        }),
        None,
    );
    assert!(without_cfg.get("editorConfigPath").is_none());
}
