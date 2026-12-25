//! A `NuGet` request never holds the input loop: `take` returns at once while
//! the request waits for its project's restore lane, and the answer, or the
//! failure with its reason, still reaches the client under the request's ID.
//! [SHARPLSP-ARCHITECTURE-ROUTING] (#237)

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use lsp_server::{Message, Request, Response};
use serde_json::{Value, json};

use super::take;
use crate::host_state::Host;

/// How long `take` may hold the loop.
const PROMPT: Duration = Duration::from_secs(2);
/// How long the client stream is watched for an answer that must not arrive.
const QUIET: Duration = Duration::from_millis(200);
/// How long an answer may take once nothing holds it: a `dotnet` listing runs.
const PATIENCE: Duration = Duration::from_secs(180);

/// A request as the editor sends it.
fn request(id: i32, method: &str, params: Value) -> Request {
    Request {
        id: id.into(),
        method: method.to_owned(),
        params,
    }
}

/// The next message on the client stream, as a response.
fn reply(client: &crossbeam_channel::Receiver<Message>) -> Result<Response> {
    match client.recv_timeout(PATIENCE).context("no reply arrived")? {
        Message::Response(response) => Ok(response),
        other => anyhow::bail!("expected a response, got {other:?}"),
    }
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_nuget_request_leaves_the_loop_at_once_and_still_answers_or_fails_under_its_id() -> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (sender, client) = crossbeam_channel::unbounded();
    let hand_over = |req: Request| take(&host, req, runtime.handle(), &sender, [None, None]);

    // Any other request is handed back untouched, and nothing is answered.
    for method in [
        "sharplsp/sortMembers",
        "textDocument/hover",
        "sharplsp/loadSolution",
    ] {
        let back = hand_over(request(1, method, json!({"kept": true})));
        let back = back.context("handed back")?;
        assert_eq!(
            (back.method.as_str(), &back.params),
            (method, &json!({"kept": true}))
        );
    }
    assert!(client.recv_timeout(QUIET).is_err(), "nothing was answered");

    // A listing waits for its project's restore lane, which a restore holds.
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("App.csproj").to_string_lossy().into_owned();
    let lane = crate::nuget::lanes::lane(&host, &project)?;
    let restoring = runtime.block_on(lane.lock());
    let target =
        json!({"id": project, "kind": "project", "displayName": "App.csproj", "path": project});
    let started = Instant::now();
    let listing = request(2, "sharplsp/nuget/installed", json!({"target": target}));
    assert!(hand_over(listing).is_none(), "the listing leaves the loop");
    assert!(started.elapsed() < PROMPT, "and the loop is free at once");
    assert!(client.recv_timeout(QUIET).is_err(), "it waits for the lane");

    // Meanwhile the loop serves others: the folder's targets answer at once.
    std::fs::write(&project, "<Project Sdk=\"Microsoft.NET.Sdk\" />")?;
    let root = dir.path().to_string_lossy();
    let targets = request(3, "sharplsp/nuget/targets", json!({"workspaceRoot": root}));
    assert!(hand_over(targets).is_none());
    let answered = reply(&client)?;
    assert_eq!(answered.id, 3.into(), "the held listing delays no one");
    let found = answered.response_result.ok().context("the targets")?;
    let paths: Vec<&str> = found
        .pointer("/targets")
        .and_then(Value::as_array)
        .context("a list of targets")?
        .iter()
        .filter_map(|target| target.get("path")?.as_str())
        .collect();
    assert_eq!(paths, [project.as_str()], "the project is the only target");

    // A request that cannot be read fails as its own error, with the reason.
    assert!(hand_over(request(4, "sharplsp/nuget/search", json!({"query": 7}))).is_none());
    let failed = reply(&client)?;
    assert_eq!(failed.id, 4.into());
    let error = failed.response_result.err().context("an answer")?;
    assert_eq!(error.code, -32603, "the loop's own error code");
    assert_eq!(
        error.message,
        "invalid type: integer `7`, expected a string"
    );

    // A compile-item edit and an import's reference leave the loop as well,
    // and say why nothing can edit the project when no C# service runs.
    let edit = json!({"projectPath": project, "include": "New.fs"});
    assert!(hand_over(request(5, "sharplsp/project/addCompileItem", edit)).is_none());
    assert_eq!(reply(&client)?.id, 5.into());
    let import = json!({"command": crate::import_command::COMMAND, "arguments": []});
    assert!(hand_over(request(6, "workspace/executeCommand", import)).is_none());
    let refused = reply(&client)?;
    assert_eq!(refused.id, 6.into());
    let error = refused.response_result.err().context("an import answer")?;
    assert_eq!(error.code, -32603);
    let other = json!({"command": "sharplsp.somethingElse", "arguments": []});
    let back = hand_over(request(7, "workspace/executeCommand", other));
    assert!(back.is_some(), "another command stays with its own route");

    // The restore ends: the listing takes the lane and answers under its ID.
    drop(restoring);
    let listed = reply(&client)?;
    assert_eq!(
        listed.id,
        2.into(),
        "the listing answers once the lane is free"
    );
    assert!(
        client.recv_timeout(QUIET).is_err(),
        "each request answers once"
    );
    Ok(())
}
