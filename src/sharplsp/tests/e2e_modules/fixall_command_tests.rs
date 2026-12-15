//! E2E for the `sharplsp.fixAll` command flow ([FIXALL-LSP], GitHub #577), F#
//! first: the one `Fix all: <title>…` action asks the scope and whether to
//! enforce through `window/showMessageRequest`, reports `$/progress`, applies
//! one annotated `workspace/applyEdit` and reports what it fixed and what
//! remains. A scripted editor answers every server request.

use super::fixall_enforce_tests::apply_edit_to_disk;
use super::fixall_fsharp_tests::{create_fsharp_fixall_workspace, unused_open_source};
use super::*;

/// Run `command` through `workspace/executeCommand`, answering each server
/// request with `answer` (anything it does not script gets `null`). Returns
/// the command's response and every server message seen before it.
fn run_command(
    client: &mut LspClient,
    command: &Value,
    mut answer: impl FnMut(&mut LspClient, &Value) -> Option<Value>,
) -> (Value, Vec<Value>) {
    let id = client.next_id();
    client.send(&json!({
        "jsonrpc": "2.0", "id": id, "method": "workspace/executeCommand",
        "params": { "command": command["command"], "arguments": command["arguments"] },
    }));
    let deadline = Instant::now() + Duration::from_mins(3);
    let mut seen = Vec::new();
    loop {
        assert!(
            Instant::now() < deadline,
            "the command never answered; saw {seen:?}"
        );
        let msg = client.recv();
        match (msg.get("method"), msg.get("id")) {
            (Some(_), Some(request)) => {
                let result = answer(client, &msg).unwrap_or(Value::Null);
                client.send(&json!({"jsonrpc": "2.0", "id": request, "result": result}));
                seen.push(msg);
            }
            (Some(_), None) => seen.push(msg),
            (None, Some(answered)) if *answered == json!(id) => return (msg, seen),
            (None, _) => {}
        }
    }
}

/// Every server message of `method` among `seen`.
fn of<'a>(seen: &'a [Value], method: &str) -> Vec<&'a Value> {
    seen.iter().filter(|m| m["method"] == method).collect()
}

/// Answer the scope question with `scope` and the enforce question with `enforce`.
fn choose(request: &Value, scope: &str, enforce: &str) -> Value {
    let asks_scope = request["params"]["actions"]
        .as_array()
        .is_some_and(|actions| actions.iter().any(|a| a["title"] == "Document"));
    json!({ "title": if asks_scope { scope } else { enforce } })
}

#[test]
fn fsharp_fix_all_command_asks_scope_and_enforce_then_applies_and_reports() {
    require_dotnet();
    let (_tmp, root) = create_fsharp_fixall_workspace();
    let mut client = LspClient::start_verbose();
    drop(client.initialize_with_root(json!(path_to_file_uri(&root))));
    let alpha = root.join("Core").join("Alpha.fs");
    let alpha_uri = path_to_file_uri(&alpha);
    client.open_document(&alpha_uri, &unused_open_source("Core.Alpha"));
    let _ready = poll_hover_until_ready(&mut client, &alpha_uri, 4, 5, Duration::from_secs(150));
    let actions = poll_fix_all_actions(&mut client, &alpha_uri, (2, 0, 16));
    let command = fix_all_command(&actions, "Remove unused open")["command"].clone();
    let files = [
        alpha.clone(),
        root.join("Core").join("Beta.fs"),
        root.join("App").join("Program.fs"),
    ];
    let read_all = || {
        files
            .iter()
            .map(|f| std::fs::read_to_string(f).expect("read source"))
            .collect::<Vec<_>>()
    };
    let original = read_all();

    // Interaction 1 — dismissing the scope question changes nothing.
    let (resp, seen) = run_command(&mut client, &command, |_, request| {
        (request["method"] != "window/showMessageRequest").then(|| json!({"applied": true}))
    });
    let questions = of(&seen, "window/showMessageRequest");
    assert_eq!(questions.len(), 1, "only the scope is asked: {seen:?}");
    assert_eq!(
        questions[0]["params"]["actions"],
        json!([{"title": "Document"}, {"title": "Project"}, {"title": "Solution"}]),
        "every supported scope is offered"
    );
    assert!(
        questions[0]["params"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("Remove unused open"))
    );
    assert!(
        of(&seen, "workspace/applyEdit").is_empty(),
        "nothing is applied: {seen:?}"
    );
    assert!(
        resp["result"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("cancelled")),
        "{resp}"
    );
    assert_eq!(read_all(), original, "no file changed");

    // Interaction 2 — Solution, fix only; the editor declines the edit.
    let (resp, seen) = run_command(&mut client, &command, |_, request| match request["method"]
        .as_str()
    {
        Some("window/showMessageRequest") => Some(choose(request, "Solution", "Fix only")),
        Some("workspace/applyEdit") => {
            Some(json!({"applied": false, "failureReason": "declined in preview"}))
        }
        _ => None,
    });
    let questions = of(&seen, "window/showMessageRequest");
    assert_eq!(questions.len(), 2, "scope, then enforcement: {seen:?}");
    assert_eq!(questions[1]["params"]["message"], "Also enforce SLSPF0102?");
    assert_eq!(
        questions[1]["params"]["actions"],
        json!([{"title": "Fix only"}, {"title": "Fix and enforce"}])
    );
    let progress = of(&seen, "$/progress");
    assert_eq!(progress.len(), 2, "progress begins and ends: {seen:?}");
    assert_eq!(progress[0]["params"]["value"]["kind"], "begin");
    assert_eq!(
        progress[0]["params"]["value"]["cancellable"], true,
        "the computation is cancellable"
    );
    assert_eq!(progress[1]["params"]["value"]["kind"], "end");
    let applies = of(&seen, "workspace/applyEdit");
    assert_eq!(applies.len(), 1, "one edit for the whole scope: {seen:?}");
    let annotations = &applies[0]["params"]["edit"]["changeAnnotations"];
    assert_eq!(applies[0]["params"]["label"], "Fix all: Remove unused open");
    assert_eq!(
        annotations["sharplsp.fixAll.scope"]["needsConfirmation"], true,
        "a solution edit is previewed"
    );
    assert!(
        annotations.get("sharplsp.enforce").is_none(),
        "fix only writes no rule: {annotations}"
    );
    assert!(
        resp["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("declined in preview")),
        "a declined edit is an error with the editor's reason: {resp}"
    );
    assert!(
        of(&seen, "window/showMessage")
            .iter()
            .any(|m| m["params"]["type"] == 1),
        "and the user is told: {seen:?}"
    );
    assert_eq!(read_all(), original, "no file changed");

    // Interaction 3 — Solution, fix only, applied: every open goes, and the
    // report counts what was fixed and what remains.
    let alpha_for_editor = alpha.clone();
    let uri_for_editor = alpha_uri.clone();
    let (resp, seen) =
        run_command(
            &mut client,
            &command,
            move |client, request| match request["method"].as_str() {
                Some("window/showMessageRequest") => Some(choose(request, "Solution", "Fix only")),
                Some("workspace/applyEdit") => {
                    apply_edit_to_disk(&request["params"]["edit"]);
                    let edited = std::fs::read_to_string(&alpha_for_editor).expect("read Alpha.fs");
                    client.change_document(&uri_for_editor, 2, &edited);
                    Some(json!({"applied": true}))
                }
                _ => None,
            },
        );
    assert!(
        resp.get("error").is_none(),
        "the applied fix succeeds: {resp}"
    );
    let result = &resp["result"];
    assert_eq!(
        (result["fixed"].clone(), result["files"].clone()),
        (json!(3), json!(3)),
        "{resp}"
    );
    assert_eq!(result["remaining"], 0, "{resp}");
    let message = result["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("Fixed 3 occurrences of SLSPF0102 in 3 files; 0 remain"),
        "{message}"
    );
    assert!(
        of(&seen, "window/showMessage")
            .iter()
            .any(|m| m["params"]["message"] == json!(message)),
        "the report is shown: {seen:?}"
    );
    for (file, text) in files.iter().zip(read_all()) {
        assert!(
            !text.contains("open System.Text"),
            "{} is fixed: {text}",
            file.display()
        );
    }

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
