//! [DIAG-LSP-REFRESH] [REFACTOR-NEVER-SILENT] — a watcher event for a file
//! the compiler's last open already read never reloads that compiler, so a
//! quick fix offered before it still resolves (GitHub #660). An editor reports
//! the files of a freshly written solution after it is opened; reloading for
//! them dropped every offered action and VS Code applied a fix with no edit.
//! A file written after the open still reloads, and still retires the offer.

use super::*;

const OTHER: &str = "namespace TestHover;\n\npublic class Other { }\n";
const SYNCED: &str =
    "namespace TestHover;\n\npublic class Other { int Synced() => syncedMarker; }\n";
const FRESH: &str = "namespace TestHover;\n\npublic class Fresh { }\n";
const USES_FRESH: &str =
    "namespace TestHover;\n\npublic class Other { object Made() => new Fresh(); }\n";

#[test]
fn stale_watcher_events_keep_offered_code_actions_and_fresh_ones_retire_them() {
    require_dotnet();
    let (tmp, root_uri, file_uri, source) = create_test_workspace();
    let project = tmp.path().join("TestHover");
    let other = project.join("Other.cs");
    std::fs::write(&other, OTHER).expect("write closed source");
    let mut client = LspClient::start_verbose();
    drop(client.initialize_with_root(json!(root_uri)));
    client.open_document(&file_uri, &source);
    let _ready = poll_hover_until_ready(&mut client, &file_uri, 3, 14, Duration::from_mins(2));

    // Interaction 1 — the editor reports files the open already read, plus one
    // closed-source edit whose sync marks the batch as processed.
    let offered = offered_action(&mut client, &file_uri);
    std::fs::write(&other, SYNCED).expect("rewrite closed source");
    let csproj = path_to_file_uri(&project.join("TestHover.csproj"));
    let changes = [(&csproj, 1), (&file_uri, 1), (&csproj, 2)]
        .map(|(uri, typ)| json!({"uri": uri, "type": typ}));
    let synced = json!({"uri": path_to_file_uri(&other), "type": 2});
    watched_batch(&mut client, &[changes.as_slice(), &[synced]].concat());
    await_error(&mut client, &path_to_file_uri(&other), "syncedMarker");

    // Interaction 2 — the action offered before the batch still resolves.
    let resolved = client.request("codeAction/resolve", offered.clone());
    assert!(
        resolved.get("error").is_none(),
        "a stale watcher event must not retire an offered action: {resolved}"
    );
    assert_eq!(
        resolved["result"]["title"], offered["title"],
        "the resolve answers the action that was offered"
    );
    assert!(
        resolved["result"]["edit"].is_object() || resolved["result"]["command"].is_object(),
        "the resolved action carries its edit: {resolved}"
    );

    // Interaction 3 — a source written after the open reloads the compiler,
    // which retires what it offered before.
    let reoffered = offered_action(&mut client, &file_uri);
    let fresh = project.join("Fresh.cs");
    std::fs::write(&fresh, FRESH).expect("write new source");
    std::fs::write(&other, USES_FRESH).expect("use the new source");
    let other_uri = path_to_file_uri(&other);
    let batch = [(path_to_file_uri(&fresh), 1), (other_uri.clone(), 2)];
    watched_batch(
        &mut client,
        &batch.map(|(uri, typ)| json!({"uri": uri, "type": typ})),
    );
    let clean = poll_error_diagnostics_until(
        &mut client,
        &other_uri,
        "Fresh",
        Duration::from_mins(2),
        <[Value]>::is_empty,
    );
    assert!(
        clean.is_empty(),
        "the reload loads the new source Other.cs uses"
    );
    let retired = client.request("codeAction/resolve", reoffered);
    let message = retired["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("the code action is no longer available"),
        "a real reload retires the offer, got: {retired}"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// The first action offered on `Calculator` that the sidecar resolves by id.
fn offered_action(client: &mut LspClient, file_uri: &str) -> Value {
    let response = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": file_uri },
            "range": {
                "start": { "line": 3, "character": 14 },
                "end": { "line": 3, "character": 23 }
            },
            "context": { "diagnostics": [] }
        }),
    );
    let actions = response["result"].as_array().cloned().unwrap_or_default();
    let action = actions
        .into_iter()
        .find(|action| action["data"]["id"].is_number());
    assert!(
        action.is_some(),
        "an action with a resolve id is offered: {response}"
    );
    action.unwrap_or_default()
}

/// Report one watched-file batch, as an editor's file watcher does.
fn watched_batch(client: &mut LspClient, changes: &[Value]) {
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({ "changes": changes }),
    );
}

/// Wait until the compiler reports `name` unresolved in `uri`: the batch that
/// wrote it has been applied, reload included.
fn await_error(client: &mut LspClient, uri: &str, name: &str) {
    let errors = poll_error_diagnostics_until(client, uri, name, Duration::from_mins(2), |items| {
        items.iter().any(|item| {
            item["message"]
                .as_str()
                .is_some_and(|text| text.contains(name))
        })
    });
    assert!(!errors.is_empty(), "{name} reached the compiler");
}
