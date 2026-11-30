//! A folder of sources moved out of the workspace retires every report its
//! sources had (GitHub #637). `mv` is one native rename of the directory: no
//! event names the sources inside it, and the compiler must still let them go.
//! Implements [DIAG-LSP-REFRESH] and [DIAG-TRUTH-GUARANTEES].
use super::*;

/// A source whose one compiler error (CS0103) is on line 2.
fn broken_source(class: &str) -> String {
    format!(
        "namespace Medium.Core;\npublic static class {class} {{\n public static int Value => absentIn{class};\n}}\n"
    )
}

#[test]
fn sources_folder_moved_out_of_the_workspace_retires_its_reports() {
    let workspace = broken_workspace();
    let mut client = initialized(&workspace);
    let mut traffic = Vec::new();
    workspace_diagnostic_session::warm_clean_documents(&workspace, &mut client, &mut traffic);
    idle_restore::drain_for(&mut client, Duration::from_secs(3), &mut traffic);

    // Interaction 1 — a new folder of sources is picked up without any client event.
    let folder = workspace.root.join("Core/Moved");
    std::fs::create_dir_all(&folder).expect("create the folder of sources");
    let names = ["Gone", "AlsoGone"];
    let uris: Vec<String> = names
        .iter()
        .map(|name| {
            let path = folder.join(format!("{name}.cs"));
            std::fs::write(&path, broken_source(name)).expect("write a broken source");
            path_to_file_uri(&path)
        })
        .collect();
    let mut created = Vec::new();
    idle_restore::await_compiler_refresh(&mut client, &mut created);
    traffic.extend(created);
    let loaded = complete_workspace_pull(&mut client, &mut traffic);
    let items = loaded["result"]["items"]
        .as_array()
        .expect("loaded reports");
    for uri in &uris {
        assert_error(
            report_for(items, uri)["items"]
                .as_array()
                .expect("new source errors"),
            "CS0103",
            "sharplsp-csharp",
        );
    }
    let broken_cs = path_to_file_uri(&workspace.root.join("Core/Broken.cs"));
    assert_error(
        report_for(items, &broken_cs)["items"]
            .as_array()
            .expect("the project's own error"),
        "CS0029",
        "sharplsp-csharp",
    );

    // Interaction 2 — the folder is moved out of the workspace in one rename.
    let previous: Vec<Value> = uris
        .iter()
        .map(|uri| json!({"uri": uri, "value": report_for(items, uri)["resultId"]}))
        .collect();
    let outside = tempfile::tempdir().expect("a directory outside the workspace");
    std::fs::rename(&folder, outside.path().join("Moved")).expect("move the folder away");
    assert!(!folder.exists(), "the folder left the workspace");
    let mut moved = Vec::new();
    idle_restore::await_compiler_refresh(&mut client, &mut moved);
    traffic.extend(moved);

    // Interaction 3 — each moved source's report is retired with an empty one.
    let retired = workspace_pull(&mut client, &previous, &mut traffic);
    let items = retired["result"]["items"]
        .as_array()
        .expect("retired reports");
    for (uri, before) in uris.iter().zip(&previous) {
        let report = report_for(items, uri);
        assert_eq!(report["kind"], "full", "{uri} is retired in full: {report}");
        assert_eq!(
            report["items"],
            json!([]),
            "{uri} has nothing left: {report}"
        );
        assert_ne!(
            report["resultId"], before["value"],
            "{uri} has a new result"
        );
    }
    assert_error(
        report_for(items, &broken_cs)["items"]
            .as_array()
            .expect("the project's own error survives"),
        "CS0029",
        "sharplsp-csharp",
    );

    // Interaction 4 — a fresh pull never mentions a path that no longer exists.
    let fresh = complete_workspace_pull(&mut client, &mut traffic);
    let fresh_items = fresh["result"]["items"].as_array().expect("fresh reports");
    for uri in &uris {
        assert!(
            fresh_items.iter().all(|report| report["uri"] != *uri),
            "no report for the moved {uri}"
        );
    }
    client.shutdown_and_exit();
}
