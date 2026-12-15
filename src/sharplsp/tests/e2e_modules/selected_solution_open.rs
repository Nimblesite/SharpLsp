//! The F# compiler opens the chosen solution without restoring projects
//! beside it, regardless of how the choice was made. Implements [PERF-PROGRESSIVE-LOAD]
//! and [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] (GitHub #563).

use super::fixall_fsharp_tests::write_project;
use super::workspace_diagnostic_protocol::recovery::{owned_apphosts, published_apphost_uri};
use super::*;

/// How long a cold compiler may take to answer.
const COLD: Duration = Duration::from_mins(3);

// A real SDK restore holds the compiler transport until the test releases it.
// The timeout lets a regression fail without leaving a child or hanging CI.
const RESTORE_GATE: &str = r#"<Project>
  <UsingTask TaskName="WaitForEditor" TaskFactory="RoslynCodeTaskFactory" AssemblyFile="$(MSBuildToolsPath)/Microsoft.Build.Tasks.Core.dll">
    <ParameterGroup><Release ParameterType="System.String" Required="true" /></ParameterGroup>
    <Task><Code Type="Fragment" Language="cs"><![CDATA[
      var deadline = System.Diagnostics.Stopwatch.StartNew();
      while (!System.IO.File.Exists(Release) && deadline.ElapsedMilliseconds < 60000)
          System.Threading.Thread.Sleep(25);
      if (!System.IO.File.Exists(Release))
          Log.LogError("The test did not release SDK restore.");
    ]]></Code></Task>
  </UsingTask>
  <Target Name="GateRestore" BeforeTargets="Restore">
    <Touch Files="$(MSBuildProjectDirectory)/restore.started" AlwaysCreate="true" />
    <WaitForEditor Release="$(MSBuildProjectDirectory)/restore.release" />
    <Touch Files="$(MSBuildProjectDirectory)/restore.ended" AlwaysCreate="true" />
  </Target>
</Project>"#;

/// One module declaring `value`, on its second line.
fn module(name: &str) -> String {
    format!("module {name}\nlet value = 42\n")
}

/// How many compilers the host started from the apphost `key` names.
fn running(client: &LspClient, key: &str) -> usize {
    owned_apphosts(client, &published_apphost_uri(key, key)).len()
}

/// Open `project`'s source in `root` and wait for the compiler's hover of `value`.
fn hover_of_value(client: &mut LspClient, root: &Path, project: &str) -> String {
    let path = root.join(project).join("Library.fs");
    let uri = path_to_file_uri(&path);
    client.open_document(&uri, &module(project));
    let hovered = poll_hover_until_ready(client, &uri, 1, 5, COLD);
    hovered["contents"]["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[derive(Clone, Copy)]
enum Selection {
    Configured,
    Remembered,
    Picked,
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("a folder with a solution and projects beside it");
    let root = std::fs::canonicalize(dir.path()).expect("canonical folder");
    for project in ["Inside", "Beside", "Untouched"] {
        write_project(&root, project, &[("Library.fs", module(project))], &[]);
    }
    let listed = "<Solution>\n  <Project Path=\"Inside/Inside.fsproj\" />\n</Solution>\n";
    std::fs::write(root.join("Chosen.slnx"), listed).expect("write the solution");
    std::fs::write(root.join("Other.slnx"), "<Solution />\n").expect("write another solution");
    (dir, root)
}

fn initialize_choice(client: &mut LspClient, root: &Path, selection: Selection) {
    let solution = root.join("Chosen.slnx");
    let options = match selection {
        Selection::Configured => json!({}),
        Selection::Remembered => json!({"solutionPicker":true, "solutionPath":solution}),
        Selection::Picked => json!({"solutionPicker":true}),
    };
    let initialized = client.initialize_with_options(json!(path_to_file_uri(root)), options);
    assert_rpc_ok(&initialized, "initialize on the folder");
    if matches!(selection, Selection::Picked) {
        let reply = client.request("sharplsp/loadSolution", json!({"solutionPath":solution}));
        assert_rpc_ok(&reply, "pick the solution");
        assert_eq!(reply["result"]["success"], true);
    }
}

fn assert_only_chosen_opens(selection: Selection) {
    require_dotnet();
    let (_dir, root) = fixture();
    if matches!(selection, Selection::Configured) {
        let settings = "[csharp]\nsolution_path = \"Chosen.slnx\"\n";
        std::fs::write(root.join("sharplsp.toml"), settings).expect("write the settings");
    }
    let restored = |project: &str| root.join(project).join("obj/project.assets.json").exists();

    let mut client = LspClient::spawn_in(Stdio::null(), Some(&root));
    initialize_choice(&mut client, &root, selection);

    // 1. The solution's project answers, and only it was restored.
    let inside = hover_of_value(&mut client, &root, "Inside");
    assert!(
        inside.contains("value") && inside.contains("int"),
        "{inside}"
    );
    assert!(
        restored("Inside"),
        "the chosen solution's project is restored"
    );
    assert!(!restored("Beside"), "a project beside the solution is not");
    assert!(!restored("Untouched"), "nor is any other");
    assert_eq!(
        running(&client, "SHARPLSP_FSHARP_SIDECAR_PATH"),
        1,
        "one FCS"
    );

    // 2. Opening a file of a project outside the solution does not make the
    //    compiler restore it, and the solution's project still answers.
    let beside = root.join("Beside").join("Library.fs");
    client.open_document(&path_to_file_uri(&beside), &module("Beside"));
    let again = hover_of_value(&mut client, &root, "Inside");
    assert!(
        again.contains("value"),
        "the solution still answers: {again}"
    );
    assert!(!restored("Beside"), "opening its file restores nothing");
    assert!(!restored("Untouched"), "and the rest stays untouched");

    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn a_configured_solution_is_the_only_thing_the_fsharp_compiler_opens() {
    assert_only_chosen_opens(Selection::Configured);
}

#[test]
fn a_remembered_solution_is_the_first_thing_the_fsharp_compiler_opens() {
    assert_only_chosen_opens(Selection::Remembered);
}

#[test]
fn a_picker_opens_the_chosen_solution_without_restoring_its_neighbors() {
    assert_only_chosen_opens(Selection::Picked);
}

fn wait_for_restore(project: &Path) {
    let deadline = Instant::now() + COLD;
    while !project.join("restore.started").exists() {
        assert!(Instant::now() < deadline, "the real SDK restore must start");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Syntax requests must observe edits even when compiler IPC is busy.
/// [PERF-PROGRESSIVE-LOAD]
#[test]
fn editing_and_selection_ranges_stay_responsive_during_sdk_restore() {
    require_dotnet();
    let (_dir, root) = fixture();
    let project = root.join("Inside");
    std::fs::write(project.join("Directory.Build.targets"), RESTORE_GATE)
        .expect("gate the restore of the selected SDK project");
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&root));
    initialize_choice(&mut client, &root, Selection::Picked);
    wait_for_restore(&project);

    let uri = path_to_file_uri(&project.join("Library.fs"));
    client.open_document(&uri, &module("Inside"));
    client.change_document(
        &uri,
        2,
        "module Inside\nlet value = \"live unsaved text\"\n",
    );
    let tokens_id = queue_request(
        &mut client,
        "textDocument/semanticTokens/full",
        &json!({"textDocument":{"uri":uri}}),
    );
    let selection_id = queue_request(
        &mut client,
        "textDocument/selectionRange",
        &json!({"textDocument":{"uri":uri},"positions":[{"line":1,"character":18}]}),
    );
    let outline_id = queue_request(
        &mut client,
        "textDocument/documentSymbol",
        &json!({"textDocument":{"uri":uri}}),
    );
    let (response, outline, tokens) =
        syntax_answers(&mut client, selection_id, outline_id, tokens_id);
    let ended = project.join("restore.ended").exists();
    std::fs::write(project.join("restore.release"), "").expect("release the gated restore");
    assert_rpc_ok(&response, "the syntax selection answers during restore");
    assert!(
        !ended,
        "compiler restore must still be waiting at this point"
    );
    assert_eq!(
        response["result"][0]["range"]["start"],
        json!({"line":1,"character":12}),
        "selection must come from the new unsaved string: {response}"
    );
    assert_rpc_ok(&outline, "F# outline answers before the restore ends");
    assert!(
        outline["result"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["name"] == "Inside")),
        "{outline}"
    );

    assert_full_tokens(
        &tokens.unwrap_or_else(|| next_response(&mut client)),
        tokens_id,
    );
    let hovered = poll_hover_until_ready(&mut client, &uri, 1, 5, COLD);
    let contents = hovered["contents"]["value"].as_str().unwrap_or_default();
    assert!(
        contents.contains("value") && contents.contains("string"),
        "{hovered}"
    );
    assert!(project.join("restore.ended").exists());
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

fn queue_request(client: &mut LspClient, method: &str, params: &Value) -> i32 {
    let id = client.next_id();
    client.send(&json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}));
    id
}

fn next_response(client: &mut LspClient) -> Value {
    loop {
        let message = client.recv();
        if message.get("id").is_some() {
            return message;
        }
    }
}

fn syntax_answers(
    client: &mut LspClient,
    selection_id: i32,
    outline_id: i32,
    tokens_id: i32,
) -> (Value, Value, Option<Value>) {
    let (mut selection, mut outline, mut tokens) = (None, None, None);
    while selection.is_none() || outline.is_none() {
        let response = next_response(client);
        match response["id"].as_i64() {
            Some(id) if id == i64::from(selection_id) => selection = Some(response),
            Some(id) if id == i64::from(outline_id) => outline = Some(response),
            Some(id) if id == i64::from(tokens_id) => tokens = Some(response),
            _ => panic!("unexpected response during restore: {response}"),
        }
    }
    (
        selection.expect("selection range"),
        outline.expect("outline"),
        tokens,
    )
}

fn assert_full_tokens(response: &Value, id: i32) {
    assert_eq!(response["id"], id, "semantic-token response ID");
    assert_rpc_ok(response, "pending semantic tokens finish after restore");
    assert!(
        response["result"]["data"]
            .as_array()
            .is_some_and(|data| !data.is_empty()),
        "{response}"
    );
}
