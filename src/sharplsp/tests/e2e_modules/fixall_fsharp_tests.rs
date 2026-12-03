//! E2E for F# Fix All through the host ([FIXALL-SCOPES], [FIXALL-LSP], GitHub
//! #577): "Remove unused open" (SLSPF0102) across a real two-project F# solution.
//! Each scope resolves, through the `FixAllRequest` in its `data`, to one
//! `WorkspaceEdit` deleting exactly the unused opens of that scope.

use super::*;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// A file of `module`, with one unused `open System.Text` on line 2 (0-based).
pub(super) fn unused_open_source(module: &str) -> String {
    format!("module {module}\n\nopen System.Text\n\nlet value = 1\n")
}

/// A project file compiling `files`, referencing `references`.
fn fsproj(files: &[&str], references: &[&str]) -> String {
    let compiles = files.iter().fold(String::new(), |mut items, file| {
        writeln!(items, "    <Compile Include=\"{file}\" />").unwrap_or_default();
        items
    });
    let refs = references
        .iter()
        .fold(String::new(), |mut items, reference| {
            writeln!(items, "    <ProjectReference Include=\"{reference}\" />").unwrap_or_default();
            items
        });
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
         <TargetFramework>net10.0</TargetFramework>\n  </PropertyGroup>\n  \
         <ItemGroup>\n{compiles}{refs}  </ItemGroup>\n</Project>\n"
    )
}

pub(super) fn write_project(
    root: &Path,
    name: &str,
    files: &[(&str, String)],
    references: &[&str],
) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let names: Vec<&str> = files.iter().map(|(file, _)| *file).collect();
    std::fs::write(
        dir.join(format!("{name}.fsproj")),
        fsproj(&names, references),
    )
    .unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
}

/// `Core` (Alpha.fs, Beta.fs) referenced by `App` (Program.fs), one unused open each,
/// in one `.slnx`, restored. Keep the temp dir alive for the test.
pub(super) fn create_fsharp_fixall_workspace() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_project(
        root,
        "Core",
        &[
            ("Alpha.fs", unused_open_source("Core.Alpha")),
            ("Beta.fs", unused_open_source("Core.Beta")),
        ],
        &[],
    );
    write_project(
        root,
        "App",
        &[("Program.fs", unused_open_source("App.Program"))],
        &["../Core/Core.fsproj"],
    );
    std::fs::write(
        root.join("FixAll.slnx"),
        "<Solution>\n  <Project Path=\"Core/Core.fsproj\" />\n  <Project Path=\"App/App.fsproj\" />\n</Solution>\n",
    )
    .unwrap();
    restore_project(&root.join("App"));
    let canonical = std::fs::canonicalize(root).unwrap();
    (tmp, canonical)
}

/// Every edit of a resolved fix-all deletes one whole `open` line.
fn assert_all_edits_delete_lines(resp: &Value, label: &str) {
    let edits: Vec<&Value> = resp["result"]["edit"]["changes"]
        .as_object()
        .unwrap_or_else(|| panic!("{label} must have changes: {resp}"))
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .collect();
    assert!(!edits.is_empty(), "{label} must have edits: {resp}");
    for edit in edits {
        assert_eq!(
            edit["newText"], "",
            "{label}: an unused open is deleted: {edit}"
        );
        assert_eq!(
            edit["range"]["start"]["line"], 2,
            "{label}: the open's own line: {edit}"
        );
        assert_eq!(
            edit["range"]["start"]["character"], 0,
            "{label}: from column 0: {edit}"
        );
    }
}

/// F# first ([FIXALL-SCOPES]): the same document < project < solution nesting the
/// C# fix-all has, over the F# sidecar's batch engine.
#[test]
fn fsharp_fix_all_remove_unused_open_document_project_solution_scope() {
    require_dotnet();
    let (_tmp, root) = create_fsharp_fixall_workspace();
    let mut client = LspClient::start_verbose();
    drop(client.initialize_with_root(json!(path_to_file_uri(&root))));
    let alpha = root.join("Core").join("Alpha.fs");
    let alpha_uri = path_to_file_uri(&alpha);
    client.open_document(&alpha_uri, &unused_open_source("Core.Alpha"));
    let _ready = poll_hover_until_ready(&mut client, &alpha_uri, 4, 5, Duration::from_secs(150));

    // Interaction 1 — the unused open offers one fix-all action, naming every scope.
    let actions = poll_fix_all_actions(&mut client, &alpha_uri, (2, 0, 16));
    let fix_all = fix_all_command(&actions, "Remove unused open");
    let arguments = &fix_all["command"]["arguments"][0];
    assert_eq!(
        arguments["scopes"],
        json!(["document", "project", "solution"]),
        "every scope the provider supports: {fix_all}"
    );
    assert_eq!(
        arguments["fixKey"], "SLSPF0102",
        "the fix key is the rule id: {fix_all}"
    );
    assert_eq!(arguments["uri"], json!(alpha_uri));
    assert!(
        fix_all.get("edit").is_none() && fix_all.get("data").is_none(),
        "the command computes the edit: {fix_all}"
    );

    // Interactions 2-4 — each scope resolves to exactly its files.
    let resolve = |client: &mut LspClient, scope: &str| {
        let action = fix_all_for(&actions, scope, "Remove unused open");
        let resp = client.request("codeAction/resolve", action);
        assert!(
            resp.get("error").is_none(),
            "{scope} resolve must not error: {resp}"
        );
        assert_all_edits_delete_lines(&resp, scope);
        edit_files(&resp, scope)
    };
    let document = resolve(&mut client, "document");
    assert_eq!(
        document.len(),
        1,
        "document scope touches the anchor only: {document:?}"
    );
    assert_eq!(edits_in(&document, "Alpha.fs"), 1);

    let project = resolve(&mut client, "project");
    assert_eq!(
        project.len(),
        2,
        "project scope touches Core's two files: {project:?}"
    );
    assert_eq!(edits_in(&project, "Beta.fs"), 1);
    assert_eq!(
        edits_in(&project, "Program.fs"),
        0,
        "never leaves the owning project"
    );

    let solution = resolve(&mut client, "solution");
    assert_eq!(
        solution.len(),
        3,
        "solution scope touches every project: {solution:?}"
    );
    assert_eq!(edits_in(&solution, "Program.fs"), 1);
    assert!(document.len() < project.len() && project.len() < solution.len());

    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// `Alpha.fs` as an unsaved buffer with three unused opens on lines 2-4.
const THREE_UNUSED_OPENS: &str = "module Core.Alpha\n\nopen System.Text\nopen System.IO\nopen System.Collections.Generic\n\nlet value = 1\n";

/// The `source.fixAll` actions `codeActionsOnSave` gets over the whole buffer.
fn on_save_actions(client: &mut LspClient, uri: &str, only: &str) -> Vec<Value> {
    let resp = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": uri },
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 7, "character": 0 } },
            "context": { "diagnostics": [], "only": [only] }
        }),
    );
    resp["result"].as_array().cloned().unwrap_or_default()
}

/// F# first ([FIXALL-LSP]): `codeActionsOnSave` asks over the whole document,
/// where every unused open is its own fix. The save must get exactly one
/// document-scope fix-all per fix key — one per occurrence would run the same
/// document-wide fix three times on every save — and that one action must
/// remove every unused open, while the lightbulb keeps its per-site fixes.
#[test]
fn fsharp_source_fix_all_on_save_offers_one_action_per_fix_key() {
    require_dotnet();
    let (_tmp, root) = create_fsharp_fixall_workspace();
    let mut client = LspClient::start_verbose();
    drop(client.initialize_with_root(json!(path_to_file_uri(&root))));
    let alpha_uri = path_to_file_uri(&root.join("Core").join("Alpha.fs"));
    client.open_document(&alpha_uri, THREE_UNUSED_OPENS);
    let _ready = poll_hover_until_ready(&mut client, &alpha_uri, 6, 5, Duration::from_secs(150));

    // Interaction 1 — the lightbulb on one open keeps its single-site quick fix.
    let lightbulb = poll_fix_all_actions(&mut client, &alpha_uri, (3, 0, 14));
    assert!(
        lightbulb
            .iter()
            .any(|a| title_of(a) == "Remove unused open" && a["kind"] == "quickfix"),
        "the single-site fix is still offered: {lightbulb:?}"
    );

    // Interaction 2 — the save gets one non-enforcing document fix per key.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut saved = on_save_actions(&mut client, &alpha_uri, "source.fixAll");
    while saved.is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        saved = on_save_actions(&mut client, &alpha_uri, "source.fixAll");
    }
    let unused: Vec<&Value> = saved
        .iter()
        .filter(|a| a["data"]["fixAll"]["fixKey"] == "SLSPF0102")
        .collect();
    assert_eq!(
        unused.len(),
        1,
        "one on-save action for three unused opens: {saved:?}"
    );
    assert!(
        saved.iter().all(|a| a["kind"] == "source.fixAll.sharplsp"
            && a["data"]["fixAll"]["scope"] == "document"
            && a["data"]["fixAll"]["enforce"] == false),
        "on-save actions are document-scope and never enforce: {saved:?}"
    );
    let keys: Vec<&Value> = saved
        .iter()
        .map(|a| &a["data"]["fixAll"]["fixKey"])
        .collect();
    assert!(
        keys.iter()
            .enumerate()
            .all(|(i, k)| !keys.iter().skip(i + 1).any(|other| other == k)),
        "no fix key repeats: {keys:?}"
    );

    // CodeActionKind is hierarchical (LSP 3.17): `"source": "explicit"` on
    // save asks for every source action, which contains this one (#643); a
    // sibling kind never does.
    for kind in ["source", "source.fixAll.sharplsp"] {
        let wider = on_save_actions(&mut client, &alpha_uri, kind);
        let wider_keys: Vec<&Value> = wider
            .iter()
            .map(|a| &a["data"]["fixAll"]["fixKey"])
            .collect();
        assert_eq!(wider_keys, keys, "`{kind}` gets the same on-save fixes");
    }
    let organize = on_save_actions(&mut client, &alpha_uri, "source.organizeImports");
    assert!(
        organize
            .iter()
            .all(|a| a["kind"] != "source.fixAll.sharplsp"),
        "a sibling kind never gets fix-all: {organize:?}"
    );

    // Interaction 3 — that one action deletes all three opens of the buffer.
    let resp = client.request("codeAction/resolve", unused[0].clone());
    assert!(
        resp.get("error").is_none(),
        "on-save resolve succeeds: {resp}"
    );
    let edits: Vec<&Value> = resp["result"]["edit"]["changes"]
        .as_object()
        .unwrap_or_else(|| panic!("on-save resolve has changes: {resp}"))
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .collect();
    let mut lines: Vec<u64> = edits
        .iter()
        .filter_map(|e| e["range"]["start"]["line"].as_u64())
        .collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        vec![2, 3, 4],
        "each unused open's line is deleted: {resp}"
    );
    assert!(
        edits.iter().all(|e| e["newText"] == ""),
        "deletions only: {resp}"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
