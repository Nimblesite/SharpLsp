//! E2E for the `.editorconfig` files Fix All + Enforce writes ([FIXALL-ENFORCE],
//! #639 #640 #641 #642 #644): a BOM and CRLF survive and never hide `root`, the
//! last of a repeated section is the one set, a nested override open with
//! unsaved edits keeps them, and a link cycle under the solution is scanned once.

use super::fixall_fsharp_tests::{create_fsharp_fixall_workspace, unused_open_source};
use super::*;

/// The root `.editorconfig`: BOM, CRLF, and `[*.{fs,fsi,fsx}]` twice — the
/// second, `suggestion`, is the one that takes effect.
const ROOT: &str = "\u{feff}root = true\r\n\r\n[*.{fs,fsi,fsx}]\r\ndotnet_diagnostic.SLSPF0102.severity = warning\r\n\r\n[*.{fs,fsi,fsx}]\r\ndotnet_diagnostic.SLSPF0102.severity = suggestion\r\n";

/// `Core`'s override on disk, and the editor's unsaved buffer of it.
const NESTED: &str = "[*.fs]\ndotnet_diagnostic.SLSPF0102.severity = none\n";
const NESTED_UNSAVED: &str =
    "# unsaved note\n[*.fs]\ndotnet_diagnostic.SLSPF0102.severity = none\n";

/// The whole-file text the edit writes to `uri`.
fn written<'a>(resp: &'a Value, uri: &str) -> &'a str {
    resp["result"]["edit"]["documentChanges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|op| op["textDocument"]["uri"] == uri)
        .find_map(|op| op["edits"][0]["newText"].as_str())
        .unwrap_or_else(|| panic!("no edit writes {uri}: {resp}"))
}

/// Every value `key` is given in `text`, in order.
fn values_of(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
        .collect()
}

#[test]
fn enforcing_writes_editorconfig_files_without_losing_what_is_in_them() {
    require_dotnet();
    let (_tmp, root) = create_fsharp_fixall_workspace();
    std::fs::write(root.join(".editorconfig"), ROOT).expect("seed root .editorconfig");
    let nested = root.join("Core").join(".editorconfig");
    std::fs::write(&nested, NESTED).expect("seed nested .editorconfig");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&root, root.join("Core").join("loop")).expect("link cycle");
    let mut client = LspClient::start_verbose();
    let _ = client.initialize_with_root(json!(path_to_file_uri(&root)));
    let alpha = root.join("Core").join("Alpha.fs");
    let alpha_uri = path_to_file_uri(&alpha);
    client.open_document(&alpha_uri, &unused_open_source("Core.Alpha"));
    client.open_document(&path_to_file_uri(&nested), NESTED_UNSAVED);
    let _ready = poll_hover_until_ready(&mut client, &alpha_uri, 4, 5, Duration::from_secs(150));

    // Interaction 1 — the nested `none` silences the unused open before enforcing.
    let before = poll_diagnostics_until(
        &mut client,
        &alpha_uri,
        "before",
        Duration::from_mins(2),
        |items| items.iter().all(|d| d["code"] != "SLSPF0102"),
    );
    assert!(
        before.iter().all(|d| d["code"] != "SLSPF0102"),
        "{before:?}"
    );

    // Interaction 2 — resolve Fix All + Enforce at solution scope.
    let actions = poll_fix_all_actions(&mut client, &alpha_uri, (2, 0, 16));
    let mut action = fix_all_for(&actions, "solution", "Remove unused open");
    action["data"]["fixAll"]["enforce"] = json!(true);
    let resp = client.request("codeAction/resolve", action);
    assert!(
        resp.get("error").is_none(),
        "enforce resolves despite the link cycle (#639): {resp}"
    );

    let root_text = written(&resp, &path_to_file_uri(&root.join(".editorconfig")));
    assert!(
        root_text.starts_with('\u{feff}'),
        "the BOM survives (#641): {root_text:?}"
    );
    assert_eq!(
        root_text.matches("root = true").count(),
        1,
        "root is seen through the BOM, never added twice (#641): {root_text:?}"
    );
    assert!(
        !root_text.replace("\r\n", "").contains('\n'),
        "every line ends CRLF (#640): {root_text:?}"
    );
    assert_eq!(
        values_of(root_text, "dotnet_diagnostic.SLSPF0102.severity"),
        ["warning", "error"],
        "the last repeated section, the one in effect, is set (#642): {root_text:?}"
    );
    let nested_text = written(&resp, &path_to_file_uri(&nested));
    assert!(
        nested_text.contains("# unsaved note"),
        "the unsaved buffer is the base (#644): {nested_text:?}"
    );
    assert_eq!(
        values_of(nested_text, "dotnet_diagnostic.SLSPF0102.severity").last(),
        Some(&"error".to_string()),
        "the override is enforced too, last so it wins: {nested_text:?}"
    );

    // Interaction 3 — applied, a new unused open is an error through both files.
    fixall_enforce_tests::apply_edit_to_disk(&resp["result"]["edit"]);
    client.change_document(
        &path_to_file_uri(&nested),
        2,
        &std::fs::read_to_string(&nested).expect("read nested"),
    );
    client.change_document(
        &alpha_uri,
        2,
        "module Core.Alpha\n\nopen System.IO\n\nlet value = 1\n",
    );
    let after = poll_diagnostics_until(
        &mut client,
        &alpha_uri,
        "after",
        Duration::from_mins(2),
        |items| {
            items
                .iter()
                .any(|d| d["code"] == "SLSPF0102" && d["severity"] == 1)
        },
    );
    assert_eq!(
        after.iter().filter(|d| d["code"] == "SLSPF0102").count(),
        1,
        "{after:?}"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
