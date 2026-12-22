//! A compiler starts only for its own language (#662). A workspace with no F#
//! never starts FCS, one with no C# never starts Roslyn, and one with no .NET
//! starts neither: an idle sidecar per editor window cost ~70 MB for nothing.
//! The missing language still starts lazily on its first document.
//! Implements [SCRIPT-ROUTE-LAZY] and [SIDECAR-LANGUAGE-GATE].

use super::lazy_routing::{hover_answered, open_loose, running};
#[cfg(unix)]
use super::workspace_diagnostic_protocol::recovery::{owned_apphosts, published_apphost_uri};
use super::*;

const CSHARP: &str = "SHARPLSP_CSHARP_SIDECAR_PATH";
const FSHARP: &str = "SHARPLSP_FSHARP_SIDECAR_PATH";

/// Long enough for an eagerly opened workspace to have spawned its compiler.
const SETTLE: Duration = Duration::from_secs(5);

pub(super) const CSPROJ: &str = r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>"#;
pub(super) const FSPROJ: &str = r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup><Compile Include="Library.fs" /></ItemGroup></Project>"#;
pub(super) const CS_LIB: &str =
    "namespace Gate;\npublic static class Library { public static int Value => 42; }\n";
pub(super) const FS_LIB: &str = "module Gate\nlet value = 42\n";
const SLN: &str = r#"<Solution><Project Path="App/App.csproj" /></Solution>"#;
const FS_SLN: &str = r#"<Solution><Project Path="Lib/Lib.fsproj" /></Solution>"#;
const SCRIPT: &str = "let add a b = a + b\nprintfn \"%d\" (add 1 2)\n";

/// A canonical workspace folder seeded with `files`.
pub(super) fn workspace(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("workspace");
    let root = std::fs::canonicalize(dir.path()).expect("canonical workspace");
    for (name, text) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("seed");
    }
    (dir, root)
}

/// A host initialized on `root`, as an editor opening the folder starts it.
pub(super) fn opened(root: &Path) -> LspClient {
    let mut client = LspClient::spawn_in(Stdio::null(), Some(root));
    let initialized = client.initialize_with_root(json!(path_to_file_uri(root)));
    assert_rpc_ok(&initialized, "initialize on the folder");
    client
}

/// No compiler holds the host's own input, the editor's connection: it, or the `dotnet` it
/// runs, would take messages meant for the host or wait on them forever.
/// Implements [SIDECAR-STARTUP-SPAWN].
#[cfg(unix)]
fn reads_nothing_of_the_editors(client: &LspClient) {
    let compilers = owned_apphosts(client, &published_apphost_uri(CSHARP, CSHARP));
    assert_eq!(compilers.len(), 1, "one compiler to ask");
    for compiler in compilers {
        let linked = std::fs::read_link(format!("/proc/{compiler}/fd/0"));
        let input = linked.map_or_else(
            |_| {
                let listed = std::process::Command::new("lsof")
                    .args(["-a", "-p", &compiler.to_string(), "-d", "0", "-Fn"])
                    .output()
                    .expect("ask what the compiler reads");
                String::from_utf8_lossy(&listed.stdout).into_owned()
            },
            |path| path.display().to_string(),
        );
        assert!(input.contains("/dev/null"), "{compiler} reads {input:?}");
    }
}

pub(super) fn close(mut client: LspClient) {
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn a_csharp_only_folder_never_starts_fcs_until_an_fsharp_document_opens() {
    require_dotnet();
    // F# under build output and node_modules is not the workspace's F#.
    let (_dir, root) = workspace(&[
        ("App/App.csproj", CSPROJ),
        ("App/Library.cs", CS_LIB),
        ("App/bin/Debug/Stale.fs", FS_LIB),
        ("node_modules/pkg/Vendored.fsproj", FSPROJ),
    ]);
    let mut client = opened(&root);

    // Interaction 1 — the C# compiler loads and answers; FCS never starts.
    let uri = path_to_file_uri(&root.join("App/Library.cs"));
    client.open_document(&uri, CS_LIB);
    let text = hover_answered(&mut client, &uri, 1, 48);
    assert!(text.contains("Value"), "Roslyn answers the C#: {text}");
    assert_eq!(running(&client, CSHARP), 1, "Roslyn serves the C# folder");
    #[cfg(unix)]
    reads_nothing_of_the_editors(&client);
    std::thread::sleep(SETTLE);
    assert_eq!(running(&client, FSHARP), 0, "#662: no F# code, no FCS");

    // Interaction 2 — a first F# document starts FCS lazily, without a restart.
    let script = open_loose(&mut client, &root, "Build.fsx", SCRIPT);
    let fsharp = hover_answered(&mut client, &script, 1, 14);
    assert!(fsharp.contains("add"), "FCS answers the script: {fsharp}");
    assert_eq!(running(&client, FSHARP), 1, "the F# document started FCS");
    assert_eq!(
        running(&client, CSHARP),
        1,
        "Roslyn is still the one compiler"
    );
    close(client);
}

#[test]
fn an_fsharp_only_folder_never_starts_roslyn() {
    require_dotnet();
    let (_dir, root) = workspace(&[
        ("Lib/Lib.fsproj", FSPROJ),
        ("Lib/Library.fs", FS_LIB),
        ("Lib/obj/Debug/Generated.cs", CS_LIB),
    ]);
    let mut client = opened(&root);

    let uri = path_to_file_uri(&root.join("Lib/Library.fs"));
    client.open_document(&uri, FS_LIB);
    let text = hover_answered(&mut client, &uri, 1, 4);
    assert!(text.contains("value"), "FCS answers the F#: {text}");
    assert_eq!(running(&client, FSHARP), 1, "FCS serves the F# folder");
    std::thread::sleep(SETTLE);
    assert_eq!(running(&client, CSHARP), 0, "#662: no C# code, no Roslyn");
    close(client);
}

#[test]
fn a_folder_with_no_dotnet_starts_no_compiler() {
    require_dotnet();
    let (_dir, root) = workspace(&[
        ("Cargo.toml", "[package]\nname = \"gate\"\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("README.md", "# Gate\n"),
    ]);
    let mut client = opened(&root);

    drop(open_loose(&mut client, &root, "notes.md", "# Notes\n"));
    std::thread::sleep(SETTLE);
    assert_eq!(running(&client, CSHARP), 0, "#662: no C# code, no Roslyn");
    assert_eq!(running(&client, FSHARP), 0, "#662: no F# code, no FCS");
    close(client);
}

/// Pick `solution` as the editor does once it finds or remembers it.
fn pick(client: &mut LspClient, solution: &Path) {
    let picked = client.request(
        "sharplsp/loadSolution",
        json!({ "solutionPath": solution.to_string_lossy() }),
    );
    assert_rpc_ok(&picked, "loadSolution");
    assert_eq!(picked["result"]["success"], true, "{picked}");
}

#[test]
fn a_picked_solution_starts_only_the_compilers_its_folder_needs() {
    require_dotnet();

    // Interaction 1 — the editor picks a C#-only solution: Roslyn loads it, FCS stays down.
    let (_dir, root) = workspace(&[
        ("App.slnx", SLN),
        ("App/App.csproj", CSPROJ),
        ("App/Library.cs", CS_LIB),
    ]);
    let mut client = opened(&root);
    pick(&mut client, &root.join("App.slnx"));
    let uri = path_to_file_uri(&root.join("App/Library.cs"));
    client.open_document(&uri, CS_LIB);
    let text = hover_answered(&mut client, &uri, 1, 48);
    assert!(
        text.contains("Value"),
        "Roslyn answers the picked solution: {text}"
    );
    std::thread::sleep(SETTLE);
    assert_eq!(running(&client, CSHARP), 1, "Roslyn serves the solution");
    assert_eq!(
        running(&client, FSHARP),
        0,
        "#662: picking a C# solution never starts FCS"
    );
    close(client);

    // Interaction 2 — an F#-only solution: FCS loads it, Roslyn stays down.
    let (_dir, root) = workspace(&[
        ("Lib.slnx", FS_SLN),
        ("Lib/Lib.fsproj", FSPROJ),
        ("Lib/Library.fs", FS_LIB),
    ]);
    let mut client = opened(&root);
    pick(&mut client, &root.join("Lib.slnx"));
    let uri = path_to_file_uri(&root.join("Lib/Library.fs"));
    client.open_document(&uri, FS_LIB);
    let text = hover_answered(&mut client, &uri, 1, 4);
    assert!(
        text.contains("value"),
        "FCS answers the picked solution: {text}"
    );
    std::thread::sleep(SETTLE);
    assert_eq!(running(&client, FSHARP), 1, "FCS serves the solution");
    assert_eq!(
        running(&client, CSHARP),
        0,
        "#662: picking an F# solution never starts Roslyn"
    );
    close(client);
}

const BROKEN_CS: &str =
    "namespace Gate;\npublic static class Broken {\n public static int Value => \"oops\";\n}\n";

/// Pull the whole workspace until `done` holds for its reports, as VS Code does.
fn workspace_until(
    client: &mut LspClient,
    what: &str,
    done: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    use super::workspace_diagnostic_support::{completed_pull, workspace_reports};
    let deadline = std::time::Instant::now() + Duration::from_mins(2);
    let mut traffic = Vec::new();
    loop {
        let params = json!({"previousResultIds":[]});
        let response = completed_pull(client, "workspace/diagnostic", &params, &mut traffic);
        let items = workspace_reports(&response).to_vec();
        if done(&items) {
            return items;
        }
        assert!(std::time::Instant::now() < deadline, "{what}: {items:?}");
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Error codes the workspace report holds for `uri`.
fn errors_for(items: &[Value], uri: &str) -> Vec<String> {
    items
        .iter()
        .filter(|item| item["uri"] == uri)
        .flat_map(|item| item["items"].as_array().cloned().unwrap_or_default())
        .filter(|d| d["severity"] == 1)
        .map(|d| d["code"].to_string())
        .collect()
}

#[test]
fn switching_to_an_fsharp_solution_drops_the_previous_csharp_solution() {
    require_dotnet();
    let (_dir, root) = workspace(&[
        ("cs/App.slnx", SLN),
        ("cs/App/App.csproj", CSPROJ),
        ("cs/App/Broken.cs", BROKEN_CS),
        ("fs/Lib.slnx", FS_SLN),
        ("fs/Lib/Lib.fsproj", FSPROJ),
        ("fs/Lib/Library.fs", FS_LIB),
    ]);
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&root.join("cs")));
    let initialized = client.initialize_with_capabilities(
        json!(path_to_file_uri(&root.join("cs"))),
        json!({"textDocument":{"diagnostic":{}},"workspace":{"diagnostics":{"refreshSupport":true}}}),
    );
    assert_rpc_ok(&initialized, "initialize a pull session");
    let broken = path_to_file_uri(&root.join("cs/App/Broken.cs"));
    let library = path_to_file_uri(&root.join("fs/Lib/Library.fs"));

    // Interaction 1 — the C# solution reports its closed file's compiler error.
    pick(&mut client, &root.join("cs/App.slnx"));
    let items = workspace_until(&mut client, "C# error reported", |items| {
        errors_for(items, &broken)
            .iter()
            .any(|code| code.contains("CS0029"))
    });
    assert!(errors_for(&items, &library).is_empty(), "no F# loaded yet");

    // Interaction 2 — the F#-only pick replaces the workspace: the C# solution's
    // errors leave the report instead of lingering from a stale Roslyn workspace.
    pick(&mut client, &root.join("fs/Lib.slnx"));
    let items = workspace_until(&mut client, "F# solution reported alone", |items| {
        items.iter().any(|item| item["uri"] == library) && errors_for(items, &broken).is_empty()
    });
    assert!(
        items.iter().all(|item| item["uri"] != broken),
        "the unselected C# solution is out of the workspace: {items:?}"
    );
    assert!(
        errors_for(&items, &library).is_empty(),
        "the F# solution is clean"
    );
    assert_eq!(
        running(&client, FSHARP),
        1,
        "FCS serves the picked solution"
    );
    close(client);
}

const OUTSIDE_SLN: &str = r#"<Solution><Project Path="../src/App/App.csproj" /></Solution>"#;
const CONFIG: &str = "[csharp]\nsolution_path = \"build/All.slnx\"\n";

#[test]
fn a_configured_solution_whose_projects_sit_outside_its_folder_still_opens_eagerly() {
    require_dotnet();
    // `build/All.slnx` lists `../src/App/App.csproj`: no code beside the solution.
    let (_dir, root) = workspace(&[
        ("sharplsp.toml", CONFIG),
        ("build/All.slnx", OUTSIDE_SLN),
        ("src/App/App.csproj", CSPROJ),
        ("src/App/Library.cs", CS_LIB),
    ]);
    let client = opened(&root);

    // Interaction 1 — with no document open, the configured solution loads as
    // it did in v0.37.0: Roslyn starts for it, FCS does not.
    std::thread::sleep(SETTLE);
    assert_eq!(
        running(&client, CSHARP),
        1,
        "the configured C# solution opens before any document"
    );
    assert_eq!(running(&client, FSHARP), 0, "#662: no F# project, no FCS");
    let mut client = client;

    // Interaction 2 — the solution's project answers for a document under `src`.
    let uri = path_to_file_uri(&root.join("src/App/Library.cs"));
    client.open_document(&uri, CS_LIB);
    let text = hover_answered(&mut client, &uri, 1, 48);
    assert!(
        text.contains("Value"),
        "Roslyn answers from the solution: {text}"
    );
    assert_eq!(running(&client, CSHARP), 1, "still the one C# compiler");

    // Interaction 3 — the editor picks the same solution: it reloads in Roslyn
    // rather than starting no compiler at all.
    pick(&mut client, &root.join("build/All.slnx"));
    let text = hover_answered(&mut client, &uri, 1, 48);
    assert!(
        text.contains("Value"),
        "the picked solution still answers: {text}"
    );
    assert_eq!(
        running(&client, CSHARP),
        1,
        "the pick reopens the one Roslyn"
    );
    close(client);
}

const MIXED_SLN: &str = r#"<Solution><Project Path="Web/Web.csproj" /><Project Path="../lib/Lib/Lib.fsproj" /></Solution>"#;
const BROKEN_FS: &str = "module Gate\nlet value : int = \"oops\"\n";

#[test]
fn a_picked_solution_starts_every_compiler_its_listed_projects_need() {
    require_dotnet();
    // `app/App.slnx` lists the C# project beside it and an F# project in a
    // sibling folder: the folder alone says C#, the solution says both.
    let (_dir, root) = workspace(&[
        ("app/App.slnx", MIXED_SLN),
        ("app/Web/Web.csproj", CSPROJ),
        ("app/Web/Library.cs", CS_LIB),
        ("lib/Lib/Lib.fsproj", FSPROJ),
        ("lib/Lib/Library.fs", BROKEN_FS),
    ]);
    let app = root.join("app");
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&app));
    let initialized = client.initialize_with_capabilities(
        json!(path_to_file_uri(&app)),
        json!({"textDocument":{"diagnostic":{}},"workspace":{"diagnostics":{"refreshSupport":true}}}),
    );
    assert_rpc_ok(&initialized, "initialize a pull session");

    // Interaction 1 — the pick starts both compilers before any document opens.
    pick(&mut client, &app.join("App.slnx"));
    std::thread::sleep(SETTLE);
    assert_eq!(running(&client, CSHARP), 1, "Roslyn loads the C# project");
    assert_eq!(
        running(&client, FSHARP),
        1,
        "FCS loads the F# project the solution lists outside its folder"
    );

    // Interaction 2 — the closed F# file's compiler error reaches the editor.
    let library = path_to_file_uri(&root.join("lib/Lib/Library.fs"));
    let items = workspace_until(&mut client, "F# error reported", |items| {
        !errors_for(items, &library).is_empty()
    });
    assert!(
        errors_for(&items, &library)
            .iter()
            .any(|code| code.contains("FS0001")),
        "the listed F# project is compiled: {items:?}"
    );
    close(client);
}

/// Wait for `textDocument/publishDiagnostics` on `uri` satisfying `predicate`.
fn wait_push_diagnostics(
    client: &mut LspClient,
    uri: &str,
    what: &str,
    predicate: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut last = Vec::new();
    while std::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let msg = client.wait_for_notification("textDocument/publishDiagnostics", remaining);
        if msg["params"]["uri"].as_str() != Some(uri) {
            continue;
        }
        let diags = msg["params"]["diagnostics"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if predicate(&diags) {
            return diags;
        }
        last = diags;
    }
    panic!("{what}: last diagnostics for {uri} = {last:?}");
}

#[test]
fn fsscript_and_fsproj_route_to_fcs_without_starting_roslyn() {
    require_dotnet();
    let (_dir, root) = workspace(&[
        ("Lib/Lib.fsproj", FSPROJ),
        ("Lib/Library.fs", FS_LIB),
        ("Build.fsscript", SCRIPT),
    ]);
    let mut client = opened(&root);

    // Interaction 1 — opening and hovering on a `.fsscript` routes to FCS, never Roslyn (#670).
    let script_uri = path_to_file_uri(&root.join("Build.fsscript"));
    client.open_document(&script_uri, SCRIPT);
    let text = hover_answered(&mut client, &script_uri, 1, 14);
    assert!(text.contains("add"), "FCS answers .fsscript hover: {text}");
    assert_eq!(running(&client, FSHARP), 1, "FCS serves the F# workspace");
    assert_eq!(
        running(&client, CSHARP),
        0,
        "#670: .fsscript must never start Roslyn"
    );

    // Interaction 2 — editing `.fsscript` publishes real FCS diagnostics (`FS0001`).
    client.change_document(&script_uri, 2, "let bad : int = \"oops\"\n");
    let diags = wait_push_diagnostics(&mut client, &script_uri, "FCS error on .fsscript", |d| {
        d.iter().any(|item| item["code"].as_str() == Some("FS0001"))
    });
    assert!(
        diags
            .iter()
            .any(|item| item["source"].as_str() == Some("sharplsp-fsharp")),
        "expected sharplsp-fsharp source: {diags:?}"
    );
    assert_eq!(
        running(&client, CSHARP),
        0,
        "#670: editing .fsscript must never start Roslyn"
    );

    // Interaction 3 — opening and editing `.fsproj` on the push path routes to FCS, never Roslyn.
    let fsproj_uri = path_to_file_uri(&root.join("Lib/Lib.fsproj"));
    client.open_document(&fsproj_uri, FSPROJ);
    client.change_document(&fsproj_uri, 2, &format!("{FSPROJ}\n<!-- edit -->\n"));
    std::thread::sleep(SETTLE);
    assert_eq!(
        running(&client, CSHARP),
        0,
        "#670: editing .fsproj must never start Roslyn"
    );
    assert_eq!(running(&client, FSHARP), 1, "FCS remains the only compiler");

    // Interaction 4 — fixing `.fsscript` clears its diagnostics without waking Roslyn.
    client.change_document(&script_uri, 3, SCRIPT);
    let cleared = wait_push_diagnostics(
        &mut client,
        &script_uri,
        "cleared .fsscript diagnostics",
        <[Value]>::is_empty,
    );
    assert!(cleared.is_empty(), "fixed script has zero diagnostics");
    assert_eq!(
        running(&client, CSHARP),
        0,
        "#670: Roslyn never started for .fsscript or .fsproj"
    );
    close(client);
}
