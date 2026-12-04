//! A folder holding only file-based apps, opened as the editor's workspace
//! root the way VS Code opens a folder, loads every app the editor opens
//! (GitHub #673). The project-less root lists no documents
//! ([SCRIPT-DEGRADE]), so the opens must still reach the compiler that the
//! first open started lazily ([SCRIPT-ROUTE-LAZY]); each app stays its own
//! compilation ([SCRIPT-MULTIROOT]).
use super::*;

/// The app in `app<index>/App.cs`, as its URI and on-disk text.
fn write_app(folder: &Path, index: usize) -> (String, String) {
    let file = folder.join(format!("app{index}")).join("App.cs");
    let text = format!("System.Console.WriteLine({index});\n");
    std::fs::create_dir_all(file.parent().expect("app directory")).expect("create app dir");
    std::fs::write(&file, &text).expect("write file-based app");
    (path_to_file_uri(&file), text)
}

#[test]
fn file_based_apps_load_when_their_folder_is_the_workspace_root() {
    require_dotnet();
    let folder = tempfile::tempdir().expect("folder of file-based apps");
    let apps: Vec<(String, String)> = (0..2)
        .map(|index| write_app(folder.path(), index))
        .collect();
    let mut client = LspClient::spawn_in(Stdio::null(), Some(folder.path()));
    let root = path_to_file_uri(folder.path());
    assert_rpc_ok(
        &client.initialize_with_root(json!(root)),
        "initialize with the folder as the workspace root",
    );

    // Interaction 1 — the editor opens every app in the folder.
    for (uri, text) in &apps {
        client.open_document(uri, text);
    }

    // Interaction 2 — each app answers hover on `Console` and pulls clean.
    for (uri, _) in &apps {
        let hover = poll_hover_until_ready(&mut client, uri, 0, 10, Duration::from_secs(90));
        assert!(
            hover["contents"]["value"]
                .as_str()
                .is_some_and(|value| value.contains("Console")),
            "hover on Console resolves the BCL type in {uri}: {hover}"
        );
        let errors = poll_error_diagnostics_until(
            &mut client,
            uri,
            "a loaded file-based app",
            Duration::from_mins(1),
            <[Value]>::is_empty,
        );
        assert!(errors.is_empty(), "{uri} compiles clean: {errors:?}");
    }

    // Interaction 3 — an edit reaches the compiler: an unknown name in one
    // app is reported there and nowhere else.
    let (broken, _) = &apps[1];
    client.change_document(broken, 2, "System.Console.WriteLine(missingName);\n");
    let errors = poll_error_diagnostics_until(
        &mut client,
        broken,
        "an edited file-based app",
        Duration::from_mins(1),
        |items| !items.is_empty(),
    );
    assert!(
        errors.iter().any(|item| item["message"]
            .as_str()
            .is_some_and(|text| text.contains("missingName"))),
        "the edit's unknown name is reported: {errors:?}"
    );
    let (untouched, _) = &apps[0];
    assert!(
        pull_error_diagnostics(&mut client, untouched, "the untouched app").is_empty(),
        "the other app is its own compilation and stays clean"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
