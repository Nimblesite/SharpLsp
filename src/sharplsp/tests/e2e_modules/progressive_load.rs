//! A mixed C#/F# solution loads in the background: while both compilers are
//! held inside their restore, the Solution Explorer's tree and every syntax
//! answer still arrive promptly; each project then reports its load steps, each
//! language closes with `ready`, and picking the solution the host already holds
//! loads nothing again. Implements [PERF-PROGRESSIVE-LOAD] (GitHub #563).

use std::collections::{BTreeMap, BTreeSet};

use super::fixall_fsharp_tests::write_project;
use super::*;

#[path = "progressive_load_partial.rs"]
mod partial;

/// How long a cold compiler may take once released.
pub(super) const COLD: Duration = Duration::from_mins(3);
/// The longest any answer may take while a compiler is busy loading.
pub(super) const PROMPT: Duration = Duration::from_secs(5);
/// Projects per language.
const PER_LANGUAGE: usize = 5;

/// Every SDK restore waits for `restore.release` in the workspace root, so the
/// test decides when the compilers' loads may finish.
const RESTORE_GATE: &str = r#"<Project>
  <UsingTask TaskName="WaitForTest" TaskFactory="RoslynCodeTaskFactory" AssemblyFile="$(MSBuildToolsPath)/Microsoft.Build.Tasks.Core.dll">
    <ParameterGroup><Release ParameterType="System.String" Required="true" /></ParameterGroup>
    <Task><Code Type="Fragment" Language="cs"><![CDATA[
      System.Threading.SpinWait.SpinUntil(() => System.IO.File.Exists(Release), 60000);
    ]]></Code></Task>
  </UsingTask>
  <Target Name="GateRestore" BeforeTargets="Restore">
    <Touch Files="$(MSBuildThisFileDirectory)restore.started" AlwaysCreate="true" />
    <WaitForTest Release="$(MSBuildThisFileDirectory)restore.release" />
  </Target>
</Project>"#;

/// An F# module with a record, a union and two functions.
fn fsharp_module(name: &str, index: usize) -> String {
    format!(
        "module {name}.File{index}\n\ntype Shape{index} = {{ Width: int; Height: int }}\n\n\
         type Kind{index} =\n    | Small\n    | Large of int\n\n\
         let area{index} (shape: Shape{index}) = shape.Width * shape.Height\n\n\
         let value{index} = 42\n"
    )
}

/// A C# file declaring one class with a property and a method.
fn csharp_file(name: &str, index: usize) -> String {
    format!(
        "namespace {name};\n\npublic class Widget{index}\n{{\n    public int Size {{ get; set; }}\n\n\
         public int Twice() => Size * 2;\n}}\n"
    )
}

/// A C# project with `files` source files.
fn write_csharp_project(root: &Path, name: &str, files: usize) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("project folder");
    let project = "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
        <TargetFramework>net10.0</TargetFramework><NuGetAudit>false</NuGetAudit>\
        </PropertyGroup></Project>";
    std::fs::write(dir.join(format!("{name}.csproj")), project).expect("write csproj");
    for index in 0..files {
        let file = dir.join(format!("Widget{index}.cs"));
        std::fs::write(file, csharp_file(name, index)).expect("write source");
    }
}

/// The mixed solution: `PER_LANGUAGE` F# and C# projects of three files each,
/// listed by `Mixed.slnx`, with every restore held by the gate.
pub(super) struct Solution {
    _dir: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) fsharp: Vec<String>,
    pub(super) csharp: Vec<String>,
}

impl Solution {
    pub(super) fn create() -> Self {
        let dir = tempfile::tempdir().expect("solution folder");
        let root = std::fs::canonicalize(dir.path()).expect("canonical folder");
        std::fs::write(root.join("Directory.Build.targets"), RESTORE_GATE).expect("gate");
        let fsharp: Vec<String> = (0..PER_LANGUAGE).map(|i| format!("Fs{i}")).collect();
        let csharp: Vec<String> = (0..PER_LANGUAGE).map(|i| format!("Cs{i}")).collect();
        for name in &fsharp {
            let files: Vec<(String, String)> = (0..3)
                .map(|i| (format!("File{i}.fs"), fsharp_module(name, i)))
                .collect();
            let files: Vec<(&str, String)> =
                files.iter().map(|(f, t)| (f.as_str(), t.clone())).collect();
            write_project(&root, name, &files, &[]);
        }
        for name in &csharp {
            write_csharp_project(&root, name, 3);
        }
        Self::write_slnx(&root, "Mixed.slnx", &fsharp, &csharp);
        Self {
            _dir: dir,
            root,
            fsharp,
            csharp,
        }
    }

    pub(super) fn write_slnx(root: &Path, name: &str, fsharp: &[String], csharp: &[String]) {
        let projects: String = fsharp
            .iter()
            .map(|n| format!("  <Project Path=\"{n}/{n}.fsproj\" />\n"))
            .chain(
                csharp
                    .iter()
                    .map(|n| format!("  <Project Path=\"{n}/{n}.csproj\" />\n")),
            )
            .collect();
        let slnx = format!("<Solution>\n{projects}</Solution>\n");
        std::fs::write(root.join(name), slnx).expect("write the solution");
    }

    pub(super) fn path(&self) -> PathBuf {
        self.root.join("Mixed.slnx")
    }

    pub(super) fn project_path(&self, name: &str) -> String {
        let extension = if name.starts_with("Fs") {
            "fsproj"
        } else {
            "csproj"
        };
        self.root
            .join(name)
            .join(format!("{name}.{extension}"))
            .to_string_lossy()
            .into_owned()
    }

    pub(super) fn release(&self) {
        std::fs::write(self.root.join("restore.release"), "").expect("release the restores");
    }

    fn restore_started(&self) -> bool {
        self.root.join("restore.started").exists()
    }
}

/// Every `sharplsp/loadProgress` seen so far, in arrival order.
#[derive(Default)]
pub(super) struct Progress(pub(super) Vec<Value>);

impl Progress {
    /// Keep `messages`' load steps.
    pub(super) fn keep(&mut self, messages: impl IntoIterator<Item = Value>) {
        self.0.extend(
            messages
                .into_iter()
                .filter(|m| m["method"] == "sharplsp/loadProgress")
                .map(|m| m["params"].clone()),
        );
    }

    pub(super) fn of(&self, language: &str, phase: &str) -> Vec<&Value> {
        self.0
            .iter()
            .filter(|step| step["language"] == language && step["phase"] == phase)
            .collect()
    }

    pub(super) fn ready(&self, language: &str) -> bool {
        !self.of(language, "ready").is_empty()
    }
}

/// Send `method` and time its answer, keeping the load steps that arrive first.
pub(super) fn timed(
    client: &mut LspClient,
    progress: &mut Progress,
    method: &str,
    params: Value,
) -> (Value, Duration) {
    let started = Instant::now();
    let (reply, seen) = client.request_collecting_notifications(method, params);
    progress.keep(seen);
    (reply, started.elapsed())
}

/// Read messages until both languages announced `ready`, or panic after `COLD`.
pub(super) fn until_ready(client: &mut LspClient, progress: &mut Progress) {
    let deadline = Instant::now() + COLD;
    while !(progress.ready("fsharp") && progress.ready("csharp")) {
        assert!(
            Instant::now() < deadline,
            "both compilers announce ready: {:?}",
            progress.0
        );
        progress.keep([client.recv()]);
    }
}

/// Wait until a compiler is inside a held restore: the load has begun and cannot end.
fn until_restore_held(solution: &Solution, client: &mut LspClient, progress: &mut Progress) {
    let deadline = Instant::now() + COLD;
    while !solution.restore_started() {
        assert!(Instant::now() < deadline, "a compiler reaches its restore");
        let (_, _) = timed(
            client,
            progress,
            "textDocument/foldingRange",
            json!({
                "textDocument": {"uri": path_to_file_uri(&solution.root.join("Cs0/Widget0.cs"))}
            }),
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The tree lists every project, each with its own files' declarations.
fn assert_full_tree(solution: &Solution, tree: &Value) {
    let projects = tree["result"]["projects"].as_array().expect("projects");
    assert_eq!(
        projects.len(),
        2 * PER_LANGUAGE,
        "every project is listed: {tree}"
    );
    for project in projects {
        let name = project["name"].as_str().expect("project name");
        let files = project["symbols"].as_array().expect("files");
        assert_eq!(files.len(), 3, "{name} lists its three files");
        let text = project["symbols"].to_string();
        if name.starts_with("Fs") {
            assert!(
                text.contains("area0") && text.contains("Shape2"),
                "{name}: {text}"
            );
            assert!(text.contains("Large"), "{name}'s union cases are listed");
        } else {
            assert!(
                text.contains("Widget0") && text.contains("Twice"),
                "{name}: {text}"
            );
        }
        assert_eq!(
            project["path"],
            solution.project_path(name),
            "{name} names its file"
        );
    }
}

/// One language's steps: each project loads exactly once, counted 1..=total.
fn assert_language_steps(
    progress: &Progress,
    language: &str,
    expected: &[String],
    solution: &Solution,
) {
    let loaded = progress.of(language, "loaded");
    let projects: BTreeSet<String> = loaded
        .iter()
        .map(|s| s["project"].as_str().expect("project").to_owned())
        .collect();
    let wanted: BTreeSet<String> = expected.iter().map(|n| solution.project_path(n)).collect();
    assert_eq!(
        projects, wanted,
        "{language}: every project loads, once each"
    );
    assert_eq!(
        loaded.len(),
        expected.len(),
        "{language}: no project loads twice"
    );
    let counts: BTreeSet<u64> = loaded.iter().filter_map(|s| s["done"].as_u64()).collect();
    let expected_counts: BTreeSet<u64> =
        (1..=u64::try_from(expected.len()).expect("count")).collect();
    assert_eq!(counts, expected_counts, "{language}: done counts 1..=total");
    assert!(
        loaded.iter().all(|s| s["total"] == expected.len()),
        "{language}: total is the language's project count"
    );
    let solution_path = solution.path().to_string_lossy().into_owned();
    assert!(
        loaded.iter().all(|s| s["solutionPath"] == solution_path),
        "{language}: every step names the solution it loads"
    );
    assert!(
        progress
            .of(language, "ready")
            .iter()
            .all(|s| s["solutionPath"] == solution_path),
        "{language}: ready names the solution"
    );
    let restoring: BTreeMap<String, u64> = progress
        .of(language, "restoring")
        .iter()
        .map(|s| {
            (
                s["project"].as_str().unwrap_or_default().to_owned(),
                s["total"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    assert!(
        restoring.len() >= expected.len(),
        "{language}: each project's restore is reported"
    );
}

#[test]
fn explicit_solution_load_tags_project_and_terminal_progress_with_its_request() {
    require_dotnet();
    let solution = Solution::create();
    solution.release();
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&solution.root));
    assert_rpc_ok(
        &client.initialize_with_options(
            json!(path_to_file_uri(&solution.root)),
            json!({"solutionPicker": true}),
        ),
        "initialize",
    );
    let mut progress = Progress::default();
    let (reply, _) = timed(
        &mut client,
        &mut progress,
        "sharplsp/loadSolution",
        json!({"solutionPath": solution.path(), "loadId": 42}),
    );
    assert_rpc_ok(&reply, "loadSolution");
    until_ready(&mut client, &mut progress);
    for language in ["csharp", "fsharp"] {
        for phase in ["loaded", "ready"] {
            let steps = progress.of(language, phase);
            assert!(!steps.is_empty(), "{language} must report {phase}");
            assert!(
                steps.iter().all(|step| step["loadId"] == 42),
                "{language} {phase} reports only the explicit open's load ID: {steps:?}"
            );
        }
    }
    client.shutdown_and_exit();
    client.wait_with_timeout();
}

#[test]
fn a_large_mixed_solution_loads_in_the_background_with_per_project_progress() {
    require_dotnet();
    let solution = Solution::create();
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&solution.root));
    let options = json!({"solutionPicker": true, "solutionPath": solution.path()});
    assert_rpc_ok(
        &client.initialize_with_options(json!(path_to_file_uri(&solution.root)), options),
        "initialize",
    );
    let mut progress = Progress::default();

    // 1. The compilers are held inside their load; nothing has finished loading.
    until_restore_held(&solution, &mut client, &mut progress);
    assert!(
        !progress.ready("fsharp") && !progress.ready("csharp"),
        "no load is finished yet"
    );

    // 2. The explorer's whole tree — F# symbols included — answers promptly anyway.
    let params = json!({"solution": solution.path()});
    let (tree, took) = timed(
        &mut client,
        &mut progress,
        "sharplsp/workspaceSymbols",
        params.clone(),
    );
    assert!(took < PROMPT, "the tree waited {took:?} on a load");
    assert_full_tree(&solution, &tree);

    // 3. Syntax answers never queue behind the load.
    let cs = path_to_file_uri(&solution.root.join("Cs1/Widget2.cs"));
    client.open_document(&cs, &csharp_file("Cs1", 2));
    for method in [
        "textDocument/documentSymbol",
        "textDocument/foldingRange",
        "textDocument/selectionRange",
    ] {
        let mut request = json!({"textDocument": {"uri": cs}});
        if method == "textDocument/selectionRange" {
            request["positions"] = json!([{"line": 2, "character": 14}]);
        }
        let (reply, took) = timed(&mut client, &mut progress, method, request);
        assert_rpc_ok(&reply, method);
        assert!(took < PROMPT, "{method} waited {took:?}");
        assert!(!reply["result"].is_null(), "{method} answers: {reply}");
    }

    // 4. A burst of refreshes is answered, every one, with one identical tree.
    let ids: Vec<i32> = (0..8).map(|_| client.next_id()).collect();
    for id in &ids {
        client.send(&json!({"jsonrpc": "2.0", "id": id, "method": "sharplsp/workspaceSymbols", "params": params}));
    }
    let mut answers = BTreeMap::new();
    while answers.len() < ids.len() {
        let message = client.recv();
        match message.get("id").and_then(Value::as_i64) {
            Some(id) => drop(answers.insert(id, message["result"].clone())),
            None => progress.keep([message]),
        }
    }
    assert_eq!(
        answers.keys().copied().collect::<Vec<_>>(),
        ids.iter().map(|&i| i64::from(i)).collect::<Vec<_>>()
    );
    assert!(
        answers.values().all(|a| *a == tree["result"]),
        "every refresh gets the same tree"
    );

    // 5. Released, both compilers report every project, then ready.
    solution.release();
    until_ready(&mut client, &mut progress);
    assert_language_steps(&progress, "fsharp", &solution.fsharp, &solution);
    assert_language_steps(&progress, "csharp", &solution.csharp, &solution);
    assert!(
        progress.of("fsharp", "failed").is_empty() && progress.of("csharp", "failed").is_empty()
    );

    // 6. The compiler answers semantically once loaded.
    let fs = path_to_file_uri(&solution.root.join("Fs2/File1.fs"));
    client.open_document(&fs, &fsharp_module("Fs2", 1));
    let hover = poll_hover_until_ready(&mut client, &fs, 10, 5, COLD);
    assert!(
        hover.to_string().contains("int"),
        "F# hover after the load: {hover}"
    );

    // 7. Picking the solution the host holds loads nothing again.
    let before = progress.0.len();
    let (reply, took) = timed(
        &mut client,
        &mut progress,
        "sharplsp/loadSolution",
        json!({"solutionPath": solution.path()}),
    );
    assert_eq!(reply["result"]["success"], true);
    assert!(took < PROMPT, "the pick answers at once");
    let mut fresh = Progress(progress.0.split_off(before));
    until_ready(&mut client, &mut fresh);
    assert!(
        fresh.of("fsharp", "loaded").is_empty(),
        "F# loads nothing again: {:?}",
        fresh.0
    );
    assert!(
        fresh.of("csharp", "loaded").is_empty(),
        "C# loads nothing again: {:?}",
        fresh.0
    );
    assert!(
        fresh.of("csharp", "restoring").is_empty(),
        "and restores nothing"
    );

    // 8. The tree is unchanged and answers from the cache.
    let (again, took) = timed(
        &mut client,
        &mut progress,
        "sharplsp/workspaceSymbols",
        params,
    );
    assert!(took < PROMPT, "a cached tree answers at once: {took:?}");
    assert_eq!(again["result"], tree["result"], "the same tree");

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
