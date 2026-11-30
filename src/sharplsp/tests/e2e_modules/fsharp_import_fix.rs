//! E2E for #583 [REFACTOR-IMPORT-FSHARP]: `Task.Delay` with no `open` offers
//! "open System.Threading.Tasks" whichever ident the SDK's FS0039 lands on
//! (`Task` on 10.0.403, `Delay` on 10.0.404+), and applying it compiles.

use super::*;

const UNOPENED: &str = "\nlet delayed = Task.Delay(1)\n";

/// The FS0039 diagnostics of `uri`.
fn undefined(items: &[Value]) -> Vec<&Value> {
    items.iter().filter(|d| d["code"] == "FS0039").collect()
}

/// The edits an action makes to `uri`, resolving it first when it carries none.
fn edits_of(client: &mut LspClient, action: &Value, uri: &str) -> Vec<Value> {
    let resolved = if action.get("edit").is_some() {
        action.clone()
    } else {
        client.request("codeAction/resolve", action.clone())["result"].clone()
    };
    let edit = &resolved["edit"];
    edit["changes"][uri]
        .as_array()
        .cloned()
        .or_else(|| {
            edit["documentChanges"].as_array().map(|ops| {
                ops.iter()
                    .filter(|op| op["textDocument"]["uri"] == uri)
                    .flat_map(|op| op["edits"].as_array().cloned().unwrap_or_default())
                    .collect()
            })
        })
        .unwrap_or_default()
}

#[test]
fn task_delay_without_an_open_offers_and_applies_the_tasks_open() {
    require_dotnet();
    let (_tmp, root_uri, file_uri, source) = create_fsharp_test_workspace();
    let unopened = format!("{source}{UNOPENED}");
    let mut client = LspClient::start_verbose();
    let _ = client.initialize_with_root(json!(root_uri));
    client.open_document(&file_uri, &unopened);

    // Interaction 1 — FS0039 is reported on the `Task.Delay` line, on either ident.
    let line = unopened.lines().count() - 1;
    let found = poll_diagnostics_until(
        &mut client,
        &file_uri,
        "FS0039",
        Duration::from_mins(3),
        |items| !undefined(items).is_empty(),
    );
    let missing = undefined(&found);
    assert_eq!(missing.len(), 1, "{found:?}");
    let range = missing[0]["range"].clone();
    assert_eq!(range["start"]["line"], json!(line), "{range}");
    assert!(
        [json!(14), json!(19)].contains(&range["start"]["character"]),
        "on `Task` or `Delay`: {range}"
    );

    // Interaction 2 — the quick fix opens System.Threading.Tasks, at module level.
    let actions = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": file_uri },
            "range": range,
            "context": { "diagnostics": [missing[0]] }
        }),
    );
    let all = actions["result"].as_array().cloned().unwrap_or_default();
    let open = all
        .iter()
        .find(|a| {
            a["title"]
                .as_str()
                .is_some_and(|t| t.contains("open System.Threading.Tasks"))
        })
        .unwrap_or_else(|| panic!("no tasks open offered: {actions}"));
    assert_eq!(open["kind"], "quickfix", "{open}");
    let edits = edits_of(&mut client, open, &file_uri);
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(
        edits[0]["newText"].as_str().map(str::trim),
        Some("open System.Threading.Tasks")
    );
    assert!(
        edits[0]["range"]["start"]["line"].as_u64() < u64::try_from(line).ok(),
        "the open goes above its use: {edits:?}"
    );

    // Interaction 3 — applied, the file compiles: no FS0039 remains.
    let fixed = apply_text_edits(&unopened, &edits);
    assert!(fixed.contains("open System.Threading.Tasks"), "{fixed}");
    client.change_document(&file_uri, 2, &fixed);
    let after = poll_diagnostics_until(
        &mut client,
        &file_uri,
        "fixed",
        Duration::from_mins(2),
        |items| undefined(items).is_empty(),
    );
    assert!(undefined(&after).is_empty(), "{after:?}");
    assert!(
        after.iter().all(|d| d["severity"] != 1),
        "no errors remain: {after:?}"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
