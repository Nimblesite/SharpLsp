//! Lazy workspace initialization without a workspace root, as an editor opening
//! loose files starts the host: a document no compiler reads leaves the latch
//! clear for the next one, and only the opened language's compiler starts.
//! Implements [SCRIPT-ROUTE-LAZY].

use super::workspace_diagnostic_protocol::recovery::{owned_apphosts, published_apphost_uri};
use super::*;

/// A C# file-based app: `Add` is called on its second line.
const APP: &str = "static int Add(int a, int b) => a + b;\nSystem.Console.WriteLine(Add(1, 2));\n";
/// An F# script: `add` is called on its second line.
const SCRIPT: &str = "let add a b = a + b\nprintfn \"%d\" (add 1 2)\n";

/// How long a cold compiler may take to answer its first hover.
const COLD: Duration = Duration::from_mins(2);

/// A host in `dir` with no workspace root.
fn rootless(dir: &Path) -> LspClient {
    let mut client = LspClient::spawn_in(Stdio::null(), Some(dir));
    assert_rpc_ok(&client.initialize(), "initialize without a workspace root");
    client
}

/// Write `text` to `name` in `dir` and open it, returning its URI.
fn open_loose(client: &mut LspClient, dir: &Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("write a loose file");
    let uri = path_to_file_uri(&path);
    client.open_document(&uri, text);
    uri
}

/// The hover a compiler answers at `line`:`character` of `uri`, once it has loaded.
fn hover_answered(client: &mut LspClient, uri: &str, line: u32, character: u32) -> String {
    let deadline = Instant::now() + COLD;
    loop {
        let response = hover(client, uri, line, character);
        assert_rpc_ok(&response, "hover answers while the compiler loads");
        if let Some(text) = response["result"]["contents"]["value"].as_str() {
            return text.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "no compiler answered: {response}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// How many compilers the host started from the apphost the environment `key` names.
fn running(client: &LspClient, key: &str) -> usize {
    owned_apphosts(client, &published_apphost_uri(key, key)).len()
}

#[test]
fn a_document_no_compiler_reads_leaves_the_latch_clear_and_csharp_starts_only_roslyn() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("a folder of loose files");
    let mut client = rootless(dir.path());
    let _ = open_loose(&mut client, dir.path(), "README.md", "# Notes\n");
    let app = open_loose(&mut client, dir.path(), "app.cs", APP);
    let text = hover_answered(&mut client, &app, 1, 25);
    assert!(
        text.contains("Add"),
        "the C# compiler loaded the app after the README: {text}"
    );
    assert_eq!(
        running(&client, "SHARPLSP_CSHARP_SIDECAR_PATH"),
        1,
        "Roslyn serves the .cs"
    );
    assert_eq!(
        running(&client, "SHARPLSP_FSHARP_SIDECAR_PATH"),
        0,
        "no F# compiler for C#"
    );
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn an_fsharp_script_starts_only_fcs() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("a folder of loose files");
    let mut client = rootless(dir.path());
    let script = open_loose(&mut client, dir.path(), "Script.fsx", SCRIPT);
    let text = hover_answered(&mut client, &script, 1, 14);
    assert!(text.contains("add"), "FCS answers the script: {text}");
    assert_eq!(
        running(&client, "SHARPLSP_FSHARP_SIDECAR_PATH"),
        1,
        "FCS serves the .fsx"
    );
    assert_eq!(
        running(&client, "SHARPLSP_CSHARP_SIDECAR_PATH"),
        0,
        "no Roslyn for F#"
    );
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn a_script_in_a_folder_with_no_project_answers_after_a_space_and_after_a_token() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("a folder with one script and no project");
    let root = std::fs::canonicalize(dir.path()).expect("canonical folder");
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&root));
    let initialized = client.initialize_with_root(json!(path_to_file_uri(&root)));
    assert_rpc_ok(&initialized, "initialize on the folder (#497)");
    let script = open_loose(&mut client, &root, "build.fsx", SCRIPT);
    let declared = hover_answered(&mut client, &script, 0, 4);
    assert!(
        declared.contains("add"),
        "the definition after `let `: {declared}"
    );
    let called = hover_answered(&mut client, &script, 1, 14);
    assert!(
        called.contains("add"),
        "the call right after `(` (#553): {called}"
    );
    assert_eq!(
        running(&client, "SHARPLSP_FSHARP_SIDECAR_PATH"),
        1,
        "FCS serves the script"
    );
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn the_second_language_starts_on_its_first_document_without_a_restart() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("a folder of loose files in both languages");
    let mut client = rootless(dir.path());
    let app = open_loose(&mut client, dir.path(), "app.cs", APP);
    let csharp = hover_answered(&mut client, &app, 1, 25);
    assert!(csharp.contains("Add"), "Roslyn answers the app: {csharp}");
    assert_eq!(
        running(&client, "SHARPLSP_FSHARP_SIDECAR_PATH"),
        0,
        "no FCS before an F# file"
    );
    let script = open_loose(&mut client, dir.path(), "Script.fsx", SCRIPT);
    let fsharp = hover_answered(&mut client, &script, 1, 14);
    assert!(
        fsharp.contains("add"),
        "FCS answers the script opened second: {fsharp}"
    );
    assert_eq!(
        running(&client, "SHARPLSP_CSHARP_SIDECAR_PATH"),
        1,
        "one Roslyn"
    );
    assert_eq!(
        running(&client, "SHARPLSP_FSHARP_SIDECAR_PATH"),
        1,
        "one FCS"
    );
    let again = hover_answered(&mut client, &app, 1, 25);
    assert!(again.contains("Add"), "the C# app still answers: {again}");
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// A signature and its implementation: `add` is declared on the second line of each.
const SIGNATURE: &str = "module Lib\nval add: a: int -> b: int -> int\n";
/// The implementation of [`SIGNATURE`].
const IMPLEMENTATION: &str = "module Lib\nlet add a b = a + b\n";

/// A signature file is a project's when a project owns its cone, and then FCS
/// loads that project; one no project owns stays syntax-only: no workspace is
/// opened for it and it has no semantics. [SCRIPT-DETECT] [SCRIPT-CONE]
/// [SCRIPT-FSX-FSI]
#[test]
fn a_signature_file_starts_fcs_only_inside_a_project_cone() {
    require_dotnet();
    let dir = tempfile::tempdir().expect("a repository with one F# project");
    let root = std::fs::canonicalize(dir.path()).expect("canonical folder");
    std::fs::create_dir_all(root.join(".git")).expect("a repository root");
    let files = [
        ("Lib.fsi", SIGNATURE.to_owned()),
        ("Lib.fs", IMPLEMENTATION.to_owned()),
    ];
    super::fixall_fsharp_tests::write_project(&root, "Lib", &files, &[]);

    // 1. Outside the project's cone: document symbols answer from the host's
    //    own parser and hover has nothing.
    let mut loose = rootless(&root);
    let stray = open_loose(&mut loose, &root, "Stray.fsi", SIGNATURE);
    let symbols = loose.request(
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": stray } }),
    );
    assert_rpc_ok(&symbols, "syntax answers without a compiler");
    let stray_hover = hover(&mut loose, &stray, 1, 5);
    assert!(
        stray_hover["result"].is_null(),
        "no semantics: {stray_hover}"
    );
    assert_eq!(running(&loose, "SHARPLSP_CSHARP_SIDECAR_PATH"), 0);
    loose.shutdown_and_exit();
    loose.wait_with_timeout();

    // 2. Inside it: the same signature opened first loads its project, and
    //    FCS answers for the signature and then for its implementation.
    let project = root.join("Lib");
    let mut client = rootless(&project);
    let signature = path_to_file_uri(&project.join("Lib.fsi"));
    client.open_document(&signature, SIGNATURE);
    let declared = hover_answered(&mut client, &signature, 1, 5);
    assert!(declared.contains("add"), "the signature's val: {declared}");
    assert!(declared.contains("int"), "with its type: {declared}");
    let implementation = path_to_file_uri(&project.join("Lib.fs"));
    client.open_document(&implementation, IMPLEMENTATION);
    let defined = hover_answered(&mut client, &implementation, 1, 5);
    assert!(defined.contains("add"), "the implementation: {defined}");
    assert_eq!(
        running(&client, "SHARPLSP_FSHARP_SIDECAR_PATH"),
        1,
        "FCS serves the project's signature"
    );
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// Start `sharplsp` on `root` with sentinel sidecar paths and return its stderr
/// after running `after_init`.
fn host_stderr_on_workspace(root: &Path, after_init: impl FnOnce(&mut LspClient)) -> String {
    let csharp_sentinel = root.join("no-such-csharp-sidecar");
    let fsharp_sentinel = root.join("no-such-fsharp-sidecar");
    let env = [
        ("SHARPLSP_CSHARP_SIDECAR_PATH", csharp_sentinel.as_os_str()),
        ("SHARPLSP_FSHARP_SIDECAR_PATH", fsharp_sentinel.as_os_str()),
        ("RUST_LOG", std::ffi::OsStr::new("sharplsp=info")),
    ];
    let mut client = LspClient::spawn_in_with_env(Stdio::piped(), Some(root), &env);
    let initialized = client.initialize_with_root(json!(path_to_file_uri(root)));
    assert_rpc_ok(&initialized, "initialize on workspace folder");
    after_init(&mut client);
    std::thread::sleep(Duration::from_millis(150));
    let _ = client.request("sharplsp/configuration", json!({}));
    client.shutdown_and_exit();
    client.wait_with_timeout();
    client.read_stderr_to_string()
}

/// Regression test for #662: eager startup spawns only the compilers whose
/// language exists in the workspace; a non-.NET workspace spawns neither until
/// a supported document opens. Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]
/// and [SCRIPT-ROUTE-LAZY].
#[test]
fn eager_startup_spawns_only_the_languages_present_in_the_workspace() {
    let rust_repo = tempfile::tempdir().expect("a non-.NET workspace");
    std::fs::write(
        rust_repo.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\n",
    )
    .unwrap();
    let quiet_logs = host_stderr_on_workspace(rust_repo.path(), |client| {
        let _ = open_loose(client, rust_repo.path(), "README.md", "# Demo\n");
    });
    assert!(
        !quiet_logs.contains("Spawning sidecar"),
        "a non-.NET folder must spawn neither sidecar: {quiet_logs}"
    );

    let lazy_repo = tempfile::tempdir().expect("a non-.NET workspace opening a script");
    std::fs::write(
        lazy_repo.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\n",
    )
    .unwrap();
    let lazy_fs_logs = host_stderr_on_workspace(lazy_repo.path(), |client| {
        let _ = open_loose(client, lazy_repo.path(), "build.fsx", SCRIPT);
    });
    assert!(
        lazy_fs_logs.contains("Spawning sidecar sidecar=F# (FCS)")
            && !lazy_fs_logs.contains("Spawning sidecar sidecar=C# (Roslyn)"),
        "first .fsx didOpen spawns only FCS: {lazy_fs_logs}"
    );

    let cs_repo = tempfile::tempdir().expect("a C#-only workspace");
    std::fs::write(
        cs_repo.path().join("App.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\" />",
    )
    .unwrap();
    let cs_logs = host_stderr_on_workspace(cs_repo.path(), |_| {});
    assert!(
        cs_logs.contains("Spawning sidecar sidecar=C# (Roslyn)")
            && !cs_logs.contains("Spawning sidecar sidecar=F# (FCS)"),
        "a C#-only workspace spawns only Roslyn: {cs_logs}"
    );

    let fs_repo = tempfile::tempdir().expect("an F#-only solution workspace");
    std::fs::write(
        fs_repo.path().join("All.slnx"),
        "<Solution><Project Path=\"Lib/Lib.fsproj\" /></Solution>",
    )
    .unwrap();
    let fs_logs = host_stderr_on_workspace(fs_repo.path(), |_| {});
    assert!(
        fs_logs.contains("Spawning sidecar sidecar=F# (FCS)")
            && !fs_logs.contains("Spawning sidecar sidecar=C# (Roslyn)"),
        "an F#-only solution workspace spawns only FCS: {fs_logs}"
    );
}
