//! The lazy Solution Explorer: `sharplsp/workspaceSymbols` with `lazy: true`
//! lists every project without symbols, and `sharplsp/projectSymbols` answers one
//! project exactly as the full tree lists it, so a large solution's whole symbol
//! tree never travels, or sits in memory, at once. Implements
//! [PERF-PROGRESSIVE-LOAD] (GitHub #563).

use std::collections::BTreeMap;

use super::progressive_load::{Progress, Solution, timed, until_ready};
use super::*;

/// The project nodes of a tree answer, by project path.
fn by_path(tree: &Value) -> BTreeMap<String, Value> {
    tree["result"]["projects"]
        .as_array()
        .expect("projects")
        .iter()
        .map(|node| {
            (
                node["path"].as_str().expect("path").to_owned(),
                node.clone(),
            )
        })
        .collect()
}

/// Send `requests` back to back, then read every answer, by request id.
fn burst(client: &mut LspClient, requests: &[(&str, Value)]) -> BTreeMap<i64, Value> {
    let ids: Vec<i32> = requests.iter().map(|_| client.next_id()).collect();
    for (id, (method, params)) in ids.iter().zip(requests) {
        client.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }
    let mut answers = BTreeMap::new();
    while answers.len() < ids.len() {
        let message = client.recv();
        if let Some(id) = message.get("id").and_then(Value::as_i64) {
            drop(answers.insert(id, message));
        }
    }
    answers
}

#[test]
fn a_lazy_tree_lists_projects_and_each_project_answers_exactly_its_full_node() {
    require_dotnet();
    let solution = Solution::create();
    solution.release();
    let mut client = LspClient::spawn_in(Stdio::null(), Some(&solution.root));
    let options = json!({"solutionPicker": true, "solutionPath": solution.path()});
    assert_rpc_ok(
        &client.initialize_with_options(json!(path_to_file_uri(&solution.root)), options),
        "initialize",
    );
    let mut progress = Progress(Vec::new());
    until_ready(&mut client, &mut progress);
    let sln = solution.path();
    let method = "sharplsp/workspaceSymbols";

    // 1. The lazy tree lists every project, with no symbols, and is far smaller.
    let (full, _) = timed(&mut client, &mut progress, method, json!({"solution": sln}));
    let (lazy, _) = timed(
        &mut client,
        &mut progress,
        method,
        json!({"solution": sln, "lazy": true}),
    );
    assert_rpc_ok(&lazy, "lazy tree");
    let (full_nodes, lazy_nodes) = (by_path(&full), by_path(&lazy));
    assert_eq!(
        full_nodes.len(),
        solution.fsharp.len() + solution.csharp.len()
    );
    assert_eq!(
        full_nodes.keys().collect::<Vec<_>>(),
        lazy_nodes.keys().collect::<Vec<_>>(),
        "the lazy tree lists exactly the full tree's projects"
    );
    for (path, node) in &lazy_nodes {
        assert_eq!(
            node["symbols"],
            json!([]),
            "{path}: no symbols in the lazy tree"
        );
        assert_eq!(node["name"], full_nodes[path]["name"]);
        assert_eq!(node["parentFolder"], full_nodes[path]["parentFolder"]);
    }
    assert_eq!(
        lazy["result"]["solutionFolders"],
        full["result"]["solutionFolders"]
    );
    let (lazy_bytes, full_bytes) = (lazy.to_string().len(), full.to_string().len());
    assert!(
        lazy_bytes * 5 < full_bytes,
        "lazy {lazy_bytes} bytes vs full {full_bytes} bytes"
    );

    // 2. Each project's own answer is exactly its node in the full tree.
    for (path, expected) in &full_nodes {
        let (answer, _) = timed(
            &mut client,
            &mut progress,
            "sharplsp/projectSymbols",
            json!({"solution": sln, "project": path}),
        );
        assert_rpc_ok(&answer, "projectSymbols");
        assert_eq!(
            &answer["result"], expected,
            "{path}: same node as the full tree"
        );
        assert!(
            !answer["result"]["symbols"]
                .as_array()
                .expect("files")
                .is_empty(),
            "{path} lists its files' symbols"
        );
    }

    // 3. A project outside the solution, and malformed params, are refused.
    let outside = solution.root.join("Elsewhere/Elsewhere.csproj");
    let (refused, _) = timed(
        &mut client,
        &mut progress,
        "sharplsp/projectSymbols",
        json!({"solution": sln, "project": outside}),
    );
    let reason = refused["error"]["message"].as_str().expect("refusal");
    assert!(reason.contains("Elsewhere.csproj"), "{reason}");
    let (malformed, _) = timed(
        &mut client,
        &mut progress,
        "sharplsp/projectSymbols",
        json!({"solution": sln}),
    );
    assert!(
        malformed["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("project"))
    );

    // 4. A mixed burst: every request answered with its own ask's answer.
    let (fs0, cs0) = (solution.project_path("Fs0"), solution.project_path("Cs0"));
    let asks = [
        (method, json!({"solution": sln, "lazy": true})),
        (
            "sharplsp/projectSymbols",
            json!({"solution": sln, "project": fs0}),
        ),
        (
            "sharplsp/projectSymbols",
            json!({"solution": sln, "project": cs0}),
        ),
        (method, json!({"solution": sln, "lazy": true})),
        (
            "sharplsp/projectSymbols",
            json!({"solution": sln, "project": fs0}),
        ),
    ];
    let answers: Vec<Value> = burst(&mut client, &asks).into_values().collect();
    assert_eq!(answers.len(), asks.len(), "every request answered once");
    assert_eq!(answers[0]["result"], lazy["result"]);
    assert_eq!(answers[3]["result"], lazy["result"]);
    assert_eq!(answers[1]["result"], full_nodes[&fs0]);
    assert_eq!(answers[4]["result"], full_nodes[&fs0]);
    assert_eq!(answers[2]["result"], full_nodes[&cs0]);

    // 5. An unsaved edit shows in that project's next answer, and only there.
    let file = solution.root.join("Cs0/Widget0.cs");
    let edited =
        "namespace Cs0;\n\npublic class FreshlyTyped\n{\n    public int Added() => 1;\n}\n";
    client.open_document(&path_to_file_uri(&file), edited);
    let (after, _) = timed(
        &mut client,
        &mut progress,
        "sharplsp/projectSymbols",
        json!({"solution": sln, "project": cs0}),
    );
    let text = after["result"].to_string();
    assert!(
        text.contains("FreshlyTyped") && text.contains("Added"),
        "{text}"
    );
    assert!(
        !text.contains("\"Widget0\""),
        "the edited file no longer lists Widget0"
    );
    let (other, _) = timed(
        &mut client,
        &mut progress,
        "sharplsp/projectSymbols",
        json!({"solution": sln, "project": fs0}),
    );
    assert_eq!(
        other["result"], full_nodes[&fs0],
        "other projects are unchanged"
    );

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
