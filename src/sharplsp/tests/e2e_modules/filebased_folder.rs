//! Every file-based app the editor opens loads, whether the editor opened
//! their folder as the workspace root, as VS Code does, or no folder at all
//! (GitHub #673). A project-less root lists no documents ([SCRIPT-DEGRADE]),
//! so the opens must still reach the compiler the first open started lazily
//! ([SCRIPT-ROUTE-LAZY]); a compiler opened on the first app alone still
//! loads each later one; each app stays its own compilation
//! ([SCRIPT-MULTIROOT]).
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
    every_opened_app_loads(true);
}

#[test]
fn every_file_based_app_loads_when_no_folder_is_open() {
    every_opened_app_loads(false);
}

/// Open three apps, with their folder as the workspace root or with none, and
/// prove each loads, compiles alone and takes edits.
fn every_opened_app_loads(folder_is_root: bool) {
    require_dotnet();
    let folder = tempfile::tempdir().expect("folder of file-based apps");
    let apps: Vec<(String, String)> = (0..3)
        .map(|index| write_app(folder.path(), index))
        .collect();
    let mut client = LspClient::spawn_in(Stdio::null(), Some(folder.path()));
    let root = folder_is_root.then(|| json!(path_to_file_uri(folder.path())));
    assert_rpc_ok(
        &client.initialize_with_root(root.unwrap_or(Value::Null)),
        "initialize with the folder as the root, or none",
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

const PACKAGED: &str = "#:package Newtonsoft.Json@13.0.3\nusing Newtonsoft.Json.Linq;\nvar owned = new JObject();\nSystem.Console.WriteLine(owned.Count);\n";
const PLAIN: &str = "using Newtonsoft.Json.Linq;\nvar isolated = new JObject();\nSystem.Console.WriteLine(isolated.Count);\n";

/// Error codes pulled for `uri`.
fn error_codes(client: &mut LspClient, uri: &str, label: &str) -> Vec<String> {
    pull_error_diagnostics(client, uri, label)
        .iter()
        .map(|item| item["code"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// Pick `file` as the workspace, as the editor does when the user opens it.
fn pick(client: &mut LspClient, file: &Path) {
    let picked = client.request(
        "sharplsp/loadSolution",
        json!({ "solutionPath": file.to_string_lossy() }),
    );
    assert_eq!(picked["result"]["success"], true, "{picked}");
}

/// Pick, open and settle an app with a package in `folder`: its package
/// binds and it pulls clean. Its URI.
fn open_bound_packaged_app(client: &mut LspClient, folder: &Path) -> String {
    let packaged = folder.join("RootWithPackage.cs");
    std::fs::write(&packaged, PACKAGED).expect("write packaged app");
    let uri = path_to_file_uri(&packaged);
    pick(client, &packaged);
    client.open_document(&uri, PACKAGED);
    assert_packaged_app_bound(client, &uri);
    let settled = poll_error_diagnostics_until(
        client,
        &uri,
        "the packaged app settles",
        Duration::from_mins(2),
        <[Value]>::is_empty,
    );
    assert!(settled.is_empty(), "the packaged app starts clean");
    uri
}

/// The packaged app's `JObject` resolves through its package.
fn assert_packaged_app_bound(client: &mut LspClient, uri: &str) {
    let bound = poll_hover_until_ready(client, uri, 2, 17, Duration::from_mins(3));
    assert!(
        bound["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("JObject")),
        "the package binds: {bound}"
    );
}

/// The packaged app pulls no error at any sample for ten seconds.
fn assert_packaged_app_stays_clean(client: &mut LspClient, uri: &str, while_: &str) {
    let watch = Instant::now() + Duration::from_secs(10);
    while Instant::now() < watch {
        let codes = error_codes(client, uri, while_);
        assert!(
            codes.is_empty(),
            "the packaged app stays bound {while_}: {codes:?}"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Picking a neighbouring app as the workspace, as the editor does when the
/// user opens it, leaves an open app with a package bound: it is never
/// reloaded, re-restored or stripped of its package, and the package never
/// leaks into the neighbour (#673, #294). [SCRIPT-MULTIROOT]
#[test]
fn picking_a_neighbouring_app_leaves_an_open_packaged_app_bound() {
    require_dotnet();
    let folder = tempfile::tempdir().expect("folder of file-based apps");
    let mut client = LspClient::spawn_in(Stdio::null(), Some(folder.path()));
    assert_rpc_ok(&client.initialize(), "initialize with no folder");

    // Interaction 1 — the packaged app is picked, opened and binds its package.
    let packaged_uri = open_bound_packaged_app(&mut client, folder.path());

    // Interaction 2 — the neighbour is picked and opened; the packaged app
    // stays clean at every sample while it loads.
    let plain = folder.path().join("RootWithoutPackage.cs");
    std::fs::write(&plain, PLAIN).expect("write plain app");
    let plain_uri = path_to_file_uri(&plain);
    pick(&mut client, &plain);
    client.open_document(&plain_uri, PLAIN);
    assert_packaged_app_stays_clean(&mut client, &packaged_uri, "while its neighbour loads");

    // Interaction 3 — the package never leaks into the neighbour, and the
    // packaged app still binds it.
    let leaked = poll_error_diagnostics_until(
        &mut client,
        &plain_uri,
        "the plain app reports its missing package",
        Duration::from_mins(2),
        |items| items.iter().any(|item| item["code"] == "CS0246"),
    );
    assert!(
        leaked.iter().any(|item| item["message"]
            .as_str()
            .is_some_and(|text| text.contains("JObject"))),
        "JObject is unknown without the package: {leaked:?}"
    );
    assert_packaged_app_bound(&mut client, &packaged_uri);

    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// A source a restored project owns, opened while a picked file-based app is
/// the workspace (an editor tab left from an earlier session), never opens its
/// project in place of that app: the app stays loaded and bound. Only a
/// project-less *folder* trades itself for the project a file opens (#470).
/// [SCRIPT-MULTIROOT] [SHARPLSP-ARCHITECTURE-PROJECTS-CSHARP-OWNING]
#[test]
fn a_project_source_opened_beside_a_picked_app_never_replaces_it() {
    a_project_source_leaves_the_picked_app(false);
}

/// The same with the app's folder, which holds no project, open as the root
/// first: picking the app ends the folder's trade of itself for a project.
#[test]
fn a_project_source_opened_beside_an_app_picked_in_a_projectless_folder_never_replaces_it() {
    a_project_source_leaves_the_picked_app(true);
}

/// Pick a packaged app, with or without its folder open first, then open a
/// source a restored project owns, and prove the app stays loaded and bound.
fn a_project_source_leaves_the_picked_app(folder_is_root: bool) {
    require_dotnet();
    let (project, _root, owned_uri, owned_source) = create_test_workspace();
    let restored = std::process::Command::new("dotnet")
        .args(["restore", "--verbosity", "quiet"])
        .current_dir(project.path().join("TestHover"))
        .status()
        .expect("run dotnet restore");
    assert!(restored.success(), "the owning project restores");
    let folder = tempfile::tempdir().expect("folder of file-based apps");
    let mut client = LspClient::spawn_in(Stdio::null(), Some(folder.path()));
    let root = folder_is_root.then(|| json!(path_to_file_uri(folder.path())));
    assert_rpc_ok(
        &client.initialize_with_root(root.unwrap_or(Value::Null)),
        "initialize with the app's folder as the root, or none",
    );

    // Interaction 1 — the packaged app is picked, opened and binds its package.
    let packaged_uri = open_bound_packaged_app(&mut client, folder.path());

    // Interaction 2 — a source the restored project owns opens; the app stays
    // clean at every sample.
    client.open_document(&owned_uri, &owned_source);
    assert_packaged_app_stays_clean(&mut client, &packaged_uri, "while a project source opens");

    // Interaction 3 — the app still binds its package, and still takes edits.
    assert_packaged_app_bound(&mut client, &packaged_uri);
    let edited = PACKAGED.replace("owned.Count", "owned.Missing");
    client.change_document(&packaged_uri, 2, &edited);
    let errors = poll_error_diagnostics_until(
        &mut client,
        &packaged_uri,
        "the edited packaged app",
        Duration::from_mins(1),
        |items| !items.is_empty(),
    );
    assert!(
        errors.iter().any(|item| item["message"]
            .as_str()
            .is_some_and(|text| text.contains("Missing"))),
        "the edit reaches the app's own compilation: {errors:?}"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// A pick that fails to load — here an app the compiler cannot read — leaves
/// a project-less folder loading each later app it opens, as before the pick
/// (#673). [SCRIPT-DEGRADE]
#[cfg(unix)]
#[test]
fn a_failed_pick_in_a_folder_with_no_project_keeps_loading_its_apps() {
    use std::os::unix::fs::PermissionsExt;
    require_dotnet();
    let folder = tempfile::tempdir().expect("folder of file-based apps");
    let first = write_app(folder.path(), 0);
    let unreadable = folder.path().join("Unreadable.cs");
    std::fs::write(&unreadable, "System.Console.WriteLine(9);\n").expect("write app");
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000))
        .expect("make the app unreadable");
    assert!(
        std::fs::read(&unreadable).is_err(),
        "the picked app must be unreadable to this user, or the pick cannot fail"
    );
    let mut client = LspClient::spawn_in(Stdio::null(), Some(folder.path()));
    let root = path_to_file_uri(folder.path());
    assert_rpc_ok(
        &client.initialize_with_root(json!(root)),
        "initialize on the folder",
    );

    // Interaction 1 — the folder's first app loads.
    client.open_document(&first.0, &first.1);
    let hover = poll_hover_until_ready(&mut client, &first.0, 0, 10, Duration::from_secs(90));
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("Console"))
    );

    // Interaction 2 — the user picks an app the compiler cannot read.
    let picked = client.request(
        "sharplsp/loadSolution",
        json!({ "solutionPath": unreadable.to_string_lossy() }),
    );
    assert!(picked.get("id").is_some(), "the pick is answered: {picked}");
    // A pull waits out the pick's load, so the failed open has settled before
    // the next app opens; the app loaded before it is untouched.
    let kept = poll_error_diagnostics_until(
        &mut client,
        &first.0,
        "the first app after the failed pick",
        Duration::from_mins(1),
        <[Value]>::is_empty,
    );
    assert!(
        kept.is_empty(),
        "the failed pick leaves the first app clean"
    );

    // Interaction 3 — the next app opened in the folder still loads and compiles.
    let second = write_app(folder.path(), 1);
    client.open_document(&second.0, &second.1);
    let hover = poll_hover_until_ready(&mut client, &second.0, 0, 10, Duration::from_secs(90));
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("Console")),
        "a later app still loads: {hover}"
    );
    let errors = poll_error_diagnostics_until(
        &mut client,
        &second.0,
        "the later app",
        Duration::from_mins(1),
        <[Value]>::is_empty,
    );
    assert!(
        errors.is_empty(),
        "the later app compiles clean: {errors:?}"
    );
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o644))
        .expect("restore permissions for cleanup");

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
