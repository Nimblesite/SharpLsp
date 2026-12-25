//! An editor that takes pushed diagnostics, on a real mixed F# and C#
//! solution: what was published for a source is cleared once the source
//! leaves the workspace (deleted, its folder moved away, dropped from its
//! project, or its whole project folder moved away), and the sources that
//! stay keep their findings. Nothing tells the server but its own watcher.
//! [DIAG-LSP-REFRESH] [DIAG-PUSH-GATE] (#636)
use super::*;
use fixtures_medium::{MediumWorkspace, create_medium_workspace};
use workspace_diagnostic_support::{BROKEN_CS, BROKEN_FS};

/// How long the compilers may take to settle on what is shown.
const PATIENCE: Duration = Duration::from_secs(150);

/// An F# source whose one compiler error (FS0001) is a type mismatch.
const LEAVING_FS: &str = "module Medium.FsDomain.Leaving\n\nlet value: int = \"oops\"\n";

/// A C# source whose one compiler error (CS0103) names an absent symbol.
fn broken_cs(class: &str) -> String {
    format!(
        "namespace Medium.Core;\npublic static class {class} {{\n public static int Value => absentIn{class};\n}}\n"
    )
}

/// The Compile item that lists `Leaving.fs`.
const LEAVING_ITEM: &str = "    <Compile Include=\"Leaving.fs\" />\n";

/// The F# project compiling `Domain.fs`, `Calculations.fs` and then the
/// `extra` Compile items.
fn fsproj(extra: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    <TargetFramework>net9.0</TargetFramework>\n    <OutputType>Library</OutputType>\n  </PropertyGroup>\n  <ItemGroup>\n    <Compile Include=\"Domain.fs\" />\n    <Compile Include=\"Calculations.fs\" />\n{extra}  </ItemGroup>\n</Project>"
    )
}

/// Every publication the editor received, in order: the document and the
/// codes of its findings.
#[derive(Default)]
struct Shown(Vec<(String, Vec<String>)>);

impl Shown {
    /// Record `message` when it publishes a document's findings.
    fn take(&mut self, message: &Value) {
        if message["method"] != "textDocument/publishDiagnostics" {
            return;
        }
        let codes = message["params"]["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|finding| finding["code"].as_str().map(str::to_owned))
            .collect();
        let uri = message["params"]["uri"].as_str().unwrap_or_default();
        self.0.push((uri.to_owned(), codes));
    }

    /// The codes of every publication for `uri` from `mark` on, in order.
    fn since(&self, mark: usize, uri: &str) -> Vec<&[String]> {
        self.0
            .iter()
            .skip(mark)
            .filter(|(document, _)| document == uri)
            .map(|(_, codes)| codes.as_slice())
            .collect()
    }

    /// Whether the last publication for `uri` carries `code`.
    fn shows(&self, uri: &str, code: &str) -> bool {
        self.since(0, uri)
            .last()
            .is_some_and(|codes| codes.iter().any(|shown| shown == code))
    }

    /// Whether `uri` was published from `mark` on and its last publication
    /// carries nothing.
    fn cleared(&self, mark: usize, uri: &str) -> bool {
        self.since(mark, uri)
            .last()
            .is_some_and(|codes| codes.is_empty())
    }

    /// Whether `uri` was published again from `mark` on, still with `code`.
    fn again(&self, mark: usize, uri: &str, code: &str) -> bool {
        !self.since(mark, uri).is_empty() && self.shows(uri, code)
    }
}

/// Read everything the server has sent so far: a request the input loop
/// answers at once marks the end of what was already on the wire.
fn pump(client: &mut LspClient, shown: &mut Shown) {
    let id = client.next_id();
    client.send(&json!({
        "jsonrpc": "2.0", "id": id, "method": "textDocument/foldingRange",
        "params": {"textDocument": {"uri": "file:///nowhere/Absent.cs"}}
    }));
    loop {
        let message = client.recv();
        if message.get("method").is_none() && message["id"] == json!(id) {
            return;
        }
        shown.take(&message);
    }
}

/// Pump until `settled` holds for what the editor shows; whether it did.
fn settles(client: &mut LspClient, shown: &mut Shown, settled: impl Fn(&Shown) -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    loop {
        pump(client, shown);
        if settled(shown) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// An editor that takes pushed diagnostics, initialized on the folder
/// `root`, and what it has been shown: nothing yet.
fn push_editor(root: &Path) -> (LspClient, Shown) {
    let mut client = LspClient::spawn_in(Stdio::null(), Some(root));
    let ready = client.initialize_with_root(json!(path_to_file_uri(root)));
    assert!(ready.get("error").is_none(), "initialized: {ready}");
    (client, Shown::default())
}

/// The medium solution with a broken source that stays in each language, and
/// broken sources that will leave: one deleted, a folder moved away, and one
/// dropped from its F# project.
fn haunted_workspace() -> MediumWorkspace {
    require_dotnet();
    let workspace = create_medium_workspace();
    let write = |relative: &str, text: &str| {
        let path = workspace.root.join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent folder")).expect("create folder");
        std::fs::write(path, text).expect("write a workspace file");
    };
    write("Core/Broken.cs", BROKEN_CS);
    write("Core/Deleted.cs", &broken_cs("Deleted"));
    write("Core/Moved/Gone.cs", &broken_cs("Gone"));
    write("Core/Moved/AlsoGone.cs", &broken_cs("AlsoGone"));
    write("FsDomain/Calculations.fs", BROKEN_FS);
    write("FsDomain/Leaving.fs", LEAVING_FS);
    write("FsDomain/FsDomain.fsproj", &fsproj(LEAVING_ITEM));
    workspace
}

#[test]
fn test_full_stack_pushed_findings_are_cleared_for_sources_that_leave_the_workspace() {
    let workspace = haunted_workspace();
    let uri = |relative: &str| path_to_file_uri(&workspace.root.join(relative));
    let (broken, calculations) = (uri("Core/Broken.cs"), uri("FsDomain/Calculations.fs"));
    let leaving = uri("FsDomain/Leaving.fs");
    let gone = [
        uri("Core/Deleted.cs"),
        uri("Core/Moved/Gone.cs"),
        uri("Core/Moved/AlsoGone.cs"),
    ];
    let (mut client, mut shown) = push_editor(&workspace.root);

    // Interaction 1 — the loaded solution shows every broken source's error.
    let loaded = settles(&mut client, &mut shown, |shown| {
        shown.shows(&broken, "CS0029")
            && gone.iter().all(|uri| shown.shows(uri, "CS0103"))
            && shown.shows(&calculations, "FS0001")
            && shown.shows(&leaving, "FS0001")
    });
    assert!(loaded, "every broken source is shown: {:?}", shown.0);

    // Interaction 2 — C#: one source is deleted and a folder of sources is
    // moved out of the workspace in one rename. Each is cleared; the source
    // that stays is published again with its error.
    let mark = shown.0.len();
    let outside = tempfile::tempdir().expect("a directory outside the workspace");
    std::fs::remove_file(workspace.root.join("Core/Deleted.cs")).expect("delete a source");
    std::fs::rename(
        workspace.root.join("Core/Moved"),
        outside.path().join("Moved"),
    )
    .expect("move the folder away");
    let cleared = settles(&mut client, &mut shown, |shown| {
        gone.iter().all(|uri| shown.cleared(mark, uri)) && shown.again(mark, &broken, "CS0029")
    });
    assert!(
        cleared,
        "C# sources that left are cleared: {:?}",
        shown.0.get(mark..)
    );
    assert!(shown.shows(&calculations, "FS0001"), "F# is untouched");
    assert!(shown.shows(&leaving, "FS0001"), "F# is untouched");

    // Interaction 3 — F#: a source is dropped from its project and deleted.
    // It is cleared; the F# source that stays is published again with its error.
    let mark = shown.0.len();
    std::fs::write(workspace.root.join("FsDomain/FsDomain.fsproj"), fsproj(""))
        .expect("drop the source from its project");
    std::fs::remove_file(workspace.root.join("FsDomain/Leaving.fs")).expect("delete the source");
    let cleared = settles(&mut client, &mut shown, |shown| {
        shown.cleared(mark, &leaving) && shown.again(mark, &calculations, "FS0001")
    });
    assert!(
        cleared,
        "the F# source that left is cleared: {:?}",
        shown.0.get(mark..)
    );
    assert!(shown.shows(&broken, "CS0029"), "C# keeps its error");
    for uri in &gone {
        assert!(shown.since(mark, uri).is_empty(), "{uri} stays cleared");
    }

    // Interaction 4 — the whole F# project folder is moved out of the
    // workspace: what was shown for its sources is cleared, and C# keeps its error.
    let mark = shown.0.len();
    std::fs::rename(
        workspace.root.join("FsDomain"),
        outside.path().join("FsDomain"),
    )
    .expect("move the project folder away");
    let cleared = settles(&mut client, &mut shown, |shown| {
        shown.cleared(mark, &calculations)
    });
    assert!(
        cleared,
        "the moved project's sources are cleared: {:?}",
        shown.0.get(mark..)
    );
    assert!(shown.shows(&broken, "CS0029"), "C# keeps its error");

    client.shutdown_and_exit();
    client.wait_with_timeout();
}

/// The F# library project compiling `Broken.fs` alone.
const FSHARP_LIBRARY: &str = "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    <TargetFramework>net9.0</TargetFramework>\n    <OutputType>Library</OutputType>\n  </PropertyGroup>\n  <ItemGroup>\n    <Compile Include=\"Broken.fs\" />\n  </ItemGroup>\n</Project>";

/// A folder whose only project lives under `build/ws/App`: `project` and one
/// broken `source`, each a file name and its text. The folder, its real
/// path and the source's URI.
fn nested_workspace(
    project: (&str, &str),
    source: (&str, &str),
) -> (tempfile::TempDir, PathBuf, String) {
    require_dotnet();
    let tmp = tempfile::tempdir().expect("a workspace folder");
    let root = std::fs::canonicalize(tmp.path()).expect("the real workspace path");
    let app = root.join("build/ws/App");
    std::fs::create_dir_all(&app).expect("create the project folder");
    std::fs::write(app.join(project.0), project.1).expect("write the project");
    std::fs::write(app.join(source.0), source.1).expect("write the source");
    restore_project(&app);
    let uri = path_to_file_uri(&app.join(source.0));
    (tmp, root, uri)
}

/// The shape #636 reported: the folder holding every project the workspace
/// has is moved out of it. Nothing is left to compile, and nothing may stay
/// shown for the source that went with it, whose error is `code`.
fn every_project_leaves(project: (&str, &str), source: (&str, &str), code: &str) {
    let (_tmp, root, broken) = nested_workspace(project, source);
    let (mut client, mut shown) = push_editor(&root);

    // Interaction 1 — the project loads and its broken source shows its error.
    let loaded = settles(&mut client, &mut shown, |shown| shown.shows(&broken, code));
    assert!(loaded, "the broken source is shown: {:?}", shown.0);

    // Interaction 2 — the folder holding the project is moved away whole.
    let mark = shown.0.len();
    let outside = tempfile::tempdir().expect("a directory outside the workspace");
    std::fs::rename(root.join("build/ws"), outside.path().join("ws")).expect("move it away");
    assert!(
        !root.join("build/ws").exists(),
        "the project left the workspace"
    );
    let cleared = settles(&mut client, &mut shown, |shown| {
        shown.cleared(mark, &broken)
    });
    assert!(cleared, "nothing stays shown: {:?}", shown.0.get(mark..));

    // Interaction 3 — the server still answers, and publishes nothing more
    // for the source that is gone.
    let mark = shown.0.len();
    pump(&mut client, &mut shown);
    assert!(shown.since(mark, &broken).is_empty(), "it stays cleared");
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn test_full_stack_pushed_findings_are_cleared_when_every_fsharp_project_leaves_the_workspace() {
    every_project_leaves(
        ("App.fsproj", FSHARP_LIBRARY),
        ("Broken.fs", BROKEN_FS),
        "FS0001",
    );
}

/// The C# library project compiling every source beside it.
const CSHARP_LIBRARY: &str = "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    <TargetFramework>net9.0</TargetFramework>\n    <OutputType>Library</OutputType>\n  </PropertyGroup>\n</Project>";

#[test]
fn test_full_stack_pushed_findings_are_cleared_when_every_csharp_project_leaves_the_workspace() {
    every_project_leaves(
        ("App.csproj", CSHARP_LIBRARY),
        ("Broken.cs", BROKEN_CS),
        "CS0029",
    );
}
