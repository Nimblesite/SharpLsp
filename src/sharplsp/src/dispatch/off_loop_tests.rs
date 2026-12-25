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
use crate::sidecar::fake_compiler::{Fake, answering, empty};
use crate::tree_sitter_parse::LangId;

/// How long `take` may hold the loop.
const PROMPT: Duration = Duration::from_secs(2);
/// How long the client stream is watched for an answer that must not arrive.
const QUIET: Duration = Duration::from_millis(200);
/// How long an answer may take once nothing holds it.
const PATIENCE: Duration = Duration::from_secs(20);
/// How many edits arrive back to back.
const EDITS: i32 = 40;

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

    // A listing waits for its directory's restore lane, which a restore holds.
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("App.csproj").to_string_lossy().into_owned();
    let props = dir.path().join("Directory.Packages.props");
    std::fs::write(
        &props,
        "<Project><ItemGroup><PackageVersion Include=\"Serilog\" Version=\"4.0.0\" /></ItemGroup></Project>",
    )?;
    let props = props.to_string_lossy().into_owned();
    let lane = crate::nuget::lanes::lane(&host, &project)?;
    let restoring = runtime.block_on(lane.lock());
    let target = json!({"id": props, "kind": "buildProps", "displayName": "Directory.Packages.props", "path": props});
    let started = Instant::now();
    let listing = request(2, "sharplsp/nuget/installed", json!({"target": target}));
    assert!(hand_over(listing).is_none(), "the listing leaves the loop");
    assert!(started.elapsed() < PROMPT, "and the loop is free at once");
    assert!(client.recv_timeout(QUIET).is_err(), "it waits for the lane");

    // Meanwhile the loop serves others: a cached version list answers at once,
    host.nuget.remember_versions("serilog", &["4.0.0", "3.1.1"]);
    let versions = request(
        8,
        "sharplsp/nuget/versions",
        json!({"packageId": "Serilog"}),
    );
    assert!(hand_over(versions).is_none());
    let answered = reply(&client)?;
    assert_eq!(answered.id, 8.into(), "the held listing delays no one");
    assert_eq!(
        answered.response_result.ok(),
        Some(json!({"versions": ["4.0.0", "3.1.1"]}))
    );

    // and so do the folder's targets.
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
    assert_eq!(
        paths,
        [project.as_str(), props.as_str()],
        "the project and its props file are the targets"
    );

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

    // The restore ends: the listing takes the lane and answers under its ID.
    drop(restoring);
    let listed = reply(&client)?;
    assert_eq!(
        (listed.id, listed.response_result.ok()),
        (
            2.into(),
            Some(json!({"packages": [
                {"id": "Serilog", "requestedVersion": "4.0.0", "resolvedVersion": "4.0.0"}
            ]}))
        ),
        "the listing answers with the props file's packages once the lane is free"
    );
    assert!(
        client.recv_timeout(QUIET).is_err(),
        "each request answers once"
    );
    Ok(())
}

/// The compile items the compiler was asked to edit after `mark`, in order.
fn edited(fake: &Fake, mark: usize) -> Result<Vec<(String, String)>> {
    let edits = fake.after(mark)?.into_iter();
    edits
        .filter(|(method, _)| method.starts_with("project/"))
        .map(|(method, payload)| {
            let wire: (String, String, String, String) = rmp_serde::from_slice(&payload)?;
            Ok((method, wire.1))
        })
        .collect()
}

/// Ties the shipped queue to `src/proofs/WriteQueue.lean`: the test walks
/// `arrivingNeverWaits`, `writesRunInArrivalOrder` and `neverStalls`.
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn project_file_writes_reach_the_compiler_in_the_order_they_arrived() -> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (sender, client) = crossbeam_channel::unbounded();
    let fake = Fake::connect(&host, &runtime, answering(empty()));
    let engines = [Some(&fake.manager), None];
    let hand_over = |req: Request| take(&host, req, runtime.handle(), &sender, engines);
    let mark = fake.mark()?;

    // A write already under way holds the queue: nothing overtakes it.
    let under_way = crate::nuget::lanes::queue_write(&host).wait();
    let kinds = ["addCompileItem", "reorderCompileItems", "removeCompileItem"];
    let sent: Vec<(String, String)> = (0..EDITS)
        .zip(kinds.iter().cycle())
        .map(|(turn, kind)| (format!("project/{kind}"), format!("File{turn}.fs")))
        .collect();
    for (id, (method, include)) in (0..EDITS).zip(&sent) {
        let params = json!({"projectPath": "/work/App.fsproj", "include": include});
        let edit = request(id, &format!("sharplsp/{method}"), params);
        assert!(hand_over(edit).is_none(), "{include} leaves the loop");
    }
    assert!(
        client.recv_timeout(QUIET).is_err(),
        "every edit waits its turn"
    );
    assert_eq!(edited(&fake, mark)?, [], "and the compiler heard none");

    // A read is no write: it answers while the writes wait.
    let read = request(100, "sharplsp/nuget/search", json!({"query": 7}));
    assert!(hand_over(read).is_none());
    assert_eq!(reply(&client)?.id, 100.into(), "a read never queues");

    // The first write ends: the rest run one at a time, in arrival order.
    drop(under_way);
    let answered: Vec<_> = (0..EDITS)
        .map(|_| reply(&client).map(|reply| reply.id))
        .collect();
    let answered = answered.into_iter().collect::<Result<Vec<_>>>()?;
    let ids: Vec<lsp_server::RequestId> = (0..EDITS).map(Into::into).collect();
    assert_eq!(answered, ids, "each edit answers in the order it arrived");
    assert_eq!(
        edited(&fake, mark)?,
        sent,
        "the compiler edits in that order"
    );
    assert!(
        client.recv_timeout(QUIET).is_err(),
        "each edit answers once"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn an_edit_and_an_import_leave_the_loop_and_say_why_no_project_can_be_edited() -> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (sender, client) = crossbeam_channel::unbounded();
    let hand_over = |req: Request| take(&host, req, runtime.handle(), &sender, [None, None]);

    // A compile-item edit and an import's reference leave the loop as well,
    // and say why nothing can edit the project when no C# service runs.
    let edit = json!({"projectPath": "/work/App.fsproj", "include": "New.fs"});
    assert!(hand_over(request(5, "sharplsp/project/addCompileItem", edit)).is_none());
    let unedited = reply(&client)?;
    assert_eq!(unedited.id, 5.into());
    assert_eq!(
        unedited.response_result.ok(),
        Some(json!({
            "success": false,
            "message": crate::nuget::handlers::EDITOR_UNAVAILABLE,
            "modified": false
        })),
        "the edit says no project editor runs"
    );
    let import = json!({"command": crate::import_command::COMMAND, "arguments": []});
    assert!(hand_over(request(6, "workspace/executeCommand", import)).is_none());
    let refused = reply(&client)?;
    assert_eq!(refused.id, 6.into());
    let error = refused.response_result.err().context("an import answer")?;
    assert_eq!(error.code, -32603);
    assert_eq!(
        error.message,
        "sharplsp.addReferenceAndImport needs one argument: { title, reference }"
    );
    let other = json!({"command": "sharplsp.somethingElse", "arguments": []});
    let back = hand_over(request(7, "workspace/executeCommand", other));
    assert!(back.is_some(), "another command stays with its own route");
    assert!(client.recv_timeout(QUIET).is_err(), "each answers once");
    Ok(())
}

/// The request a busy compiler holds.
const SLOW: &str = "textDocument/references";
/// What the fake compiler hears for a framework switch.
const SWITCHED: &str = "workspace/setTargetFramework";

/// A compiler that switches to whatever framework it is asked for.
fn switching() -> crate::sidecar::fake_compiler::Answers {
    std::sync::Arc::new(|method, heard| {
        let asked = heard.last().filter(|_| method == SWITCHED);
        let wire = asked.and_then(|(_, payload)| {
            rmp_serde::from_slice::<(String, Option<String>)>(payload).ok()
        });
        let Some((_, framework)) = wire else {
            return empty();
        };
        let context = (framework, ["net48", "net8.0"], Some("/work/Lib.csproj"));
        rmp_serde::to_vec(&context).unwrap_or_default()
    })
}

/// A compiler that holds [`SLOW`] until released, and says when it began.
fn holding() -> (
    crate::sidecar::fake_compiler::Faults,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (started, began) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new((started, released));
    let faults: crate::sidecar::fake_compiler::Faults = std::sync::Arc::new(move |method, _| {
        if method == SLOW
            && let Ok(gate) = gate.lock()
        {
            let _told = gate.0.send(());
            let _released = gate.1.recv_timeout(PATIENCE);
        }
        None
    });
    (faults, began, release)
}

/// What the editor hears for one switch to `framework`, answered under `id`:
/// the change, then the refresh it accepts, then the answer.
fn heard_switch(client: &crossbeam_channel::Receiver<Message>, document: &str) -> Result<Value> {
    let next = || {
        client
            .recv_timeout(PATIENCE)
            .context("the editor hears more")
    };
    let Message::Notification(changed) = next()? else {
        anyhow::bail!("the change is announced first");
    };
    let Message::Request(refresh) = next()? else {
        anyhow::bail!("the refresh follows the change");
    };
    let Message::Response(answer) = next()? else {
        anyhow::bail!("the answer comes last");
    };
    anyhow::ensure!(changed.method == crate::target_framework::CHANGED);
    anyhow::ensure!(changed.params.pointer("/textDocument/uri") == Some(&json!(document)));
    anyhow::ensure!(refresh.method == "workspace/codeLens/refresh");
    let context = answer.response_result.ok().context("the switch answers")?;
    anyhow::ensure!(changed.params.get("active") == context.get("active"));
    Ok(json!({"id": answer.id.to_string(), "context": context}))
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_framework_switch_never_holds_the_loop_and_switches_apply_in_the_order_asked() -> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (sender, client) = crossbeam_channel::unbounded();
    let (faults, began, release) = holding();
    let fake = Fake::connect_faulting(&host, &runtime, LangId::CSharp, switching(), faults);
    let capabilities = json!({"workspace": {"codeLens": {"refreshSupport": true}}});
    crate::target_framework::remember_client(&host, &serde_json::from_value(capabilities)?);
    let hand_over = |req: Request| {
        take(
            &host,
            req,
            runtime.handle(),
            &sender,
            [Some(&fake.manager), None],
        )
    };
    let document = "file:///work/Lib.cs";
    let switch = |id: i32, framework: Value| {
        let params = json!({"textDocument": {"uri": document}, "targetFramework": framework});
        request(id, "sharplsp/setTargetFramework", params)
    };

    // The compiler is busy: two switches leave the loop at once and wait.
    let slow = std::sync::Arc::clone(&fake.manager);
    let asking = runtime.spawn(async move { slow.request(SLOW, Vec::new()).await });
    began
        .recv_timeout(PATIENCE)
        .context("the compiler is busy")?;
    let mark = fake.mark()?;
    let started = Instant::now();
    assert!(hand_over(switch(1, json!("net48"))).is_none());
    assert!(hand_over(switch(2, json!("net8.0"))).is_none());
    assert!(started.elapsed() < PROMPT, "the loop is free at once");
    assert!(
        client.recv_timeout(QUIET).is_err(),
        "nothing is announced yet"
    );

    // The compiler answers: each switch is applied, announced and answered in order.
    release.send(())?;
    let _answered = runtime.block_on(asking)??;
    let context = |active: &str| json!({"active": active, "available": ["net48", "net8.0"], "project": "/work/Lib.csproj"});
    assert_eq!(
        [
            heard_switch(&client, document)?,
            heard_switch(&client, document)?
        ],
        [
            json!({"id": "1", "context": context("net48")}),
            json!({"id": "2", "context": context("net8.0")})
        ]
    );
    let asked: Vec<(String, Option<String>)> = fake
        .since(mark, SWITCHED)?
        .iter()
        .map(|payload| Ok(rmp_serde::from_slice(payload)?))
        .collect::<Result<_>>()?;
    let path = crate::paths::uri_to_path(document)?;
    assert_eq!(
        asked,
        [
            (path.clone(), Some("net48".to_owned())),
            (path, Some("net8.0".to_owned()))
        ],
        "the compiler switched in the order asked"
    );

    // A switch that names no framework fails as its own error, with the reason.
    assert!(hand_over(switch(3, Value::Null)).is_none());
    let refused = reply(&client)?;
    let error = refused.response_result.err().context("a refusal")?;
    assert_eq!(
        (refused.id, error.code, error.message.as_str()),
        (
            3.into(),
            -32603,
            "sharplsp/setTargetFramework requires targetFramework"
        )
    );
    assert!(client.recv_timeout(QUIET).is_err(), "and announces nothing");
    Ok(())
}
