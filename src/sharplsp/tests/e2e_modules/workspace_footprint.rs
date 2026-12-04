//! `SharpLsp` writes nothing into a workspace until a feature must: starting,
//! serving requests and shutting down leave no `.sharplsp` folder, and a folder
//! without .NET projects or solutions never gets one. Implements
//! [SHARPLSP-WORKSPACE-FOOTPRINT].

use super::language_gated_start::{CS_LIB, CSPROJ, close, opened, workspace};
use super::lazy_routing::hover_answered;
use super::*;

/// The files a non-.NET folder holds: an editor opened on a Python project.
const NOT_DOTNET: [(&str, &str); 3] = [
    ("main.py", "print('hi')\n"),
    ("README.md", "# Not .NET\n"),
    ("web/package.json", "{}\n"),
];

/// Every path under `root`, relative and sorted.
fn tree(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("list workspace").flatten() {
            let path = entry.path();
            let relative = path.strip_prefix(root).expect("under root");
            found.push(relative.to_string_lossy().replace('\\', "/"));
            if path.is_dir() {
                pending.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The workspace holds no `.sharplsp` folder, and exactly `expected` otherwise.
fn untouched(root: &Path, expected: &[&str], when: &str) {
    assert!(
        !root.join(".sharplsp").exists(),
        "{when}: SharpLsp created .sharplsp in {}",
        root.display()
    );
    let listed = tree(root);
    assert_eq!(
        listed, expected,
        "{when}: SharpLsp wrote into the workspace"
    );
}

/// A profiler command over the wire, answered without an error.
fn profiler_list(client: &mut LspClient) -> Value {
    let response = client.request(
        "workspace/executeCommand",
        json!({ "command": "sharplsp.lspProfiler.cpu.list", "arguments": [{}] }),
    );
    assert!(response.get("error").is_none(), "cpu.list: {response}");
    response["result"].clone()
}

#[test]
fn a_folder_without_dotnet_projects_never_gets_a_sharplsp_folder() {
    let (_dir, root) = workspace(&NOT_DOTNET);
    let seeded = ["README.md", "main.py", "web", "web/package.json"];

    // Interaction 1 — the editor opens the folder: startup writes nothing.
    let mut client = opened(&root);
    std::thread::sleep(Duration::from_secs(2));
    untouched(&root, &seeded, "after startup");

    // Interaction 2 — the profiler answers, still without touching the folder.
    let sessions = profiler_list(&mut client);
    assert_eq!(sessions["sessions"], json!([]), "no session is recording");
    untouched(&root, &seeded, "after a profiler command");

    // Interaction 3 — shutdown leaves the folder as it was found.
    close(client);
    untouched(&root, &seeded, "after shutdown");
}

#[test]
fn a_dotnet_folder_gets_no_sharplsp_folder_from_startup_or_requests() {
    require_dotnet();
    let (_dir, root) = workspace(&[("App/App.csproj", CSPROJ), ("App/Library.cs", CS_LIB)]);
    let sharplsp = root.join(".sharplsp");

    // Interaction 1 — startup opens the project without creating .sharplsp.
    let mut client = opened(&root);
    std::thread::sleep(Duration::from_secs(2));
    assert!(!sharplsp.exists(), "startup created {}", sharplsp.display());

    // Interaction 2 — Roslyn answers a hover; nothing needs .sharplsp yet.
    let uri = path_to_file_uri(&root.join("App/Library.cs"));
    client.open_document(&uri, CS_LIB);
    let text = hover_answered(&mut client, &uri, 1, 48);
    assert!(text.contains("Value"), "Roslyn answers the C#: {text}");
    assert!(!sharplsp.exists(), "a hover created {}", sharplsp.display());

    // Interaction 3 — shutdown leaves no .sharplsp behind.
    close(client);
    assert!(
        !sharplsp.exists(),
        "shutdown created {}",
        sharplsp.display()
    );
    assert!(
        root.join("App/App.csproj").is_file(),
        "the project is intact"
    );
}
