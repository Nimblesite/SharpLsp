//! The verification mount end to end: commands over `workspace/executeCommand`,
//! Workspace Trust and `[verify]` mapping, and the document lifecycle pushing
//! `lspVerify/stateChanged`. Tests [VERIFY-ARCHITECTURE-LSP] and [VERIFY-CONFIG].

use std::time::Duration;

use anyhow::Context as _;

use lsp_server::RequestId;
use serde_json::json;

use super::*;
use lspkit_server::verify::wire::{Freshness, GenerateTestsParams, TargetLanguage, Verdict};

/// How long a test waits for the engine to answer.
const WAIT: Duration = Duration::from_secs(20);

/// A multi-thread runtime the mount spawns its work on.
fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?)
}

/// An `executeCommand` request for `command` with `arguments`.
fn command(id: i32, command: &str, arguments: &Value) -> Request {
    Request::new(
        RequestId::from(id),
        "workspace/executeCommand".to_owned(),
        json!({ "command": command, "arguments": arguments }),
    )
}

/// The next message `pick` accepts, skipping the others.
fn next<T>(
    receiver: &crossbeam_channel::Receiver<Message>,
    pick: impl Fn(Message) -> Option<T>,
) -> anyhow::Result<T> {
    loop {
        let message = receiver.recv_timeout(WAIT)?;
        if let Some(found) = pick(message) {
            return Ok(found);
        }
    }
}

/// The response to request `id`.
fn response(receiver: &crossbeam_channel::Receiver<Message>, id: i32) -> anyhow::Result<Response> {
    next(receiver, |message| match message {
        Message::Response(response) if response.id == RequestId::from(id) => Some(response),
        _ => None,
    })
}

/// The next `lspVerify/stateChanged` report.
fn state(
    receiver: &crossbeam_channel::Receiver<Message>,
) -> anyhow::Result<VerificationWorkspaceReport> {
    let params = next(receiver, |message| match message {
        Message::Notification(n) if n.method == methods::STATE_CHANGED => Some(n.params),
        _ => None,
    })?;
    Ok(serde_json::from_value(params)?)
}

/// The next `textDocument/publishDiagnostics` params.
fn published(receiver: &crossbeam_channel::Receiver<Message>) -> anyhow::Result<Value> {
    next(receiver, |message| match message {
        Message::Notification(n) if n.method == "textDocument/publishDiagnostics" => Some(n.params),
        _ => None,
    })
}

/// A host whose workspace the user trusts.
fn trusted_host() -> Host {
    let host = Host::default();
    host.set_workspace_trusted(true);
    host
}

/// A `[verify]` table with `muro` at `path`.
fn with_muro(path: &str) -> config_verify::VerifyConfig {
    let mut config = config_verify::VerifyConfig::default();
    drop(
        config
            .paths
            .insert(config_verify::VerifierId::Muro, path.to_owned()),
    );
    config
}

/// A text-document notification for `path`.
fn document(method: &str, path: &Path) -> anyhow::Result<Notification> {
    let uri = paths::native_path_to_uri(path)?;
    Ok(Notification::new(
        method.to_owned(),
        json!({ "textDocument": { "uri": uri } }),
    ))
}

#[test]
fn the_engine_config_follows_the_verify_table_and_trust() -> anyhow::Result<()> {
    let mut table = with_muro("/opt/muro");
    table.verifiers = vec![
        config_verify::VerifierId::Muro,
        config_verify::VerifierId::Lean,
    ];
    table.timeout_secs = 9;
    table.options.muro.fuel = 77;
    table.verify_on_save = false;
    let untrusted = engine_config(&table, false);
    anyhow::ensure!(untrusted.verifiers == ["muro", "lean"]);
    anyhow::ensure!((untrusted.timeout_secs, untrusted.default_fuel) == (9, 77));
    anyhow::ensure!(!untrusted.verify_on_save && !untrusted.trusted_workspace);
    anyhow::ensure!(
        untrusted.tool_paths.len() == 1
            && untrusted.tool_paths.get("muro").map(String::as_str) == Some("/opt/muro"),
        "empty paths mean PATH lookup and are left out: {:?}",
        untrusted.tool_paths
    );
    anyhow::ensure!(engine_config(&table, true).trusted_workspace);
    Ok(())
}

#[test]
fn verify_commands_are_advertised_routed_and_validated() -> anyhow::Result<()> {
    let runtime = runtime()?;
    let root = tempfile::tempdir()?;
    let (sender, receiver) = crossbeam_channel::unbounded();
    let missing = root.path().join("no-muro-here");
    let mut host = VerifyHost::mount(
        &trusted_host(),
        root.path(),
        &with_muro(&missing.to_string_lossy()),
        &sender,
    );
    let names = VerifyHost::command_names();
    anyhow::ensure!(
        names.iter().all(|n| n.starts_with("sharplsp.lspVerify.")),
        "{names:?}"
    );
    anyhow::ensure!(names.contains(&"sharplsp.lspVerify.verifyFile".to_owned()));

    anyhow::ensure!(host.dispatch(
        &command(1, "sharplsp.lspVerify.capabilities", &json!([{}])),
        &runtime,
        &sender
    ));
    let capabilities = response(&receiver, 1)?.response_result.unwrap_or_default();
    let ids: Vec<&str> = capabilities["verifiers"]
        .as_array()
        .map_or_default(|all| all.iter().filter_map(|v| v["id"].as_str()).collect());
    anyhow::ensure!(
        ids == ["lean", "leantesting", "muro", "osprey"],
        "every system, in the order of its name: {capabilities}"
    );

    anyhow::ensure!(!host.dispatch(&command(2, "sharplsp.build", &json!([])), &runtime, &sender));
    let not_a_command = Request::new(
        RequestId::from(3),
        "textDocument/hover".to_owned(),
        json!({}),
    );
    anyhow::ensure!(!host.dispatch(&not_a_command, &runtime, &sender));

    anyhow::ensure!(host.dispatch(
        &command(4, "sharplsp.lspVerify.verifyFile", &json!([1, 2])),
        &runtime,
        &sender
    ));
    let refused = response(&receiver, 4)?
        .response_result
        .err()
        .ok_or_else(|| anyhow::anyhow!("refused"))?;
    anyhow::ensure!(refused.message.contains("params"), "{}", refused.message);

    let book = root.path().join("Book.muro");
    std::fs::write(&book, "def ok : run Nat := 1\n")?;
    let verify = json!([{ "file_path": book.to_string_lossy() }]);
    anyhow::ensure!(host.dispatch(
        &command(5, "sharplsp.lspVerify.verifyFile", &verify),
        &runtime,
        &sender
    ));
    let missing_tool = response(&receiver, 5)?
        .response_result
        .err()
        .ok_or_else(|| anyhow::anyhow!("no muro"))?;
    anyhow::ensure!(
        missing_tool.code == -32012,
        "tool missing: {missing_tool:?}"
    );
    host.cancel(&json!({ "id": 5 }));
    Ok(())
}

/// A fake `muro` that proves every definition, so the test sees real engine state.
#[cfg(unix)]
fn proving_muro(dir: &Path) -> anyhow::Result<PathBuf> {
    fake_muro(
        dir,
        r#"{"schema":"muro.check/v1","version":"0.28.23","files":[{"path":"Book.muro","version":"0.28.23","status":"proved","diagnostics":[],"definitions":[{"name":"ok","kind":"evidence","status":"proved","range":{"start":{"line":1,"column":1},"end":{"line":2,"column":1}},"messages":[],"reason":null,"parties":null}]}]}"#,
    )
}

/// A fake `muro` whose protocol `meet` diverges between client and server.
#[cfg(unix)]
fn refuting_muro(dir: &Path) -> anyhow::Result<PathBuf> {
    fake_muro(
        dir,
        r#"{"schema":"muro.check/v1","version":"0.28.23","files":[{"path":"Book.muro","version":"0.28.23","status":"failed","diagnostics":[],"definitions":[{"name":"handshake","kind":"meet","status":"failed","range":{"start":{"line":3,"column":1},"end":{"line":4,"column":1}},"messages":[{"severity":"error","text":"sessions diverge","range":{"start":{"line":3,"column":5},"end":{"line":3,"column":9}}}],"reason":null,"parties":[{"name":"Client","side":"left","range":{"start":{"line":1,"column":1},"end":{"line":1,"column":7}}},{"name":"Server","side":"right","range":{"start":{"line":2,"column":1},"end":{"line":2,"column":7}}}]}]}]}"#,
    )
}

/// A fake `muro` at `dir` printing `report` for every check.
#[cfg(unix)]
fn fake_muro(dir: &Path, report: &str) -> anyhow::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("fake-muro.sh");
    let probes = dir.join("probes.log");
    let log = probes.to_string_lossy();
    let body = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo probe >> '{log}' && echo 'Muro v0.28.23' && exit 0\nprintf '%s\\n' '{report}'\n"
    );
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    Ok(script)
}

/// The proved book's lens shows its badge and re-verifies; its actions start with
/// Verify file; an unverified file is left to the rest of the server.
fn lenses_and_actions(
    host: &mut VerifyHost,
    book: &Path,
    runtime: &tokio::runtime::Runtime,
    sender: &crossbeam_channel::Sender<Message>,
    receiver: &crossbeam_channel::Receiver<Message>,
) -> anyhow::Result<()> {
    let lens_request = |id: i32, method: &str| -> anyhow::Result<Request> {
        let uri = paths::native_path_to_uri(book)?;
        let params = json!({ "textDocument": { "uri": uri }, "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } }, "context": { "diagnostics": [] } });
        Ok(Request::new(RequestId::from(id), method.to_owned(), params))
    };
    let mut ask = |id: i32, method: &str| -> anyhow::Result<Value> {
        anyhow::ensure!(host.answer_document(&lens_request(id, method)?, runtime, sender));
        Ok(response(receiver, id)?.response_result.unwrap_or_default())
    };
    let lenses = ask(20, "textDocument/codeLens")?;
    anyhow::ensure!(
        lenses.as_array().map(Vec::len) == Some(1),
        "one lens per obligation: {lenses}"
    );
    anyhow::ensure!(
        lenses[0]["command"]["title"]
            .as_str()
            .is_some_and(|t| t.starts_with("✓ Proved") && t.contains("model only")),
        "a Muro proof is proved but honestly model-only: {lenses}"
    );
    anyhow::ensure!(
        lenses[0]["command"]["command"] == "sharplsp.lspVerify.verifyFile",
        "{lenses}"
    );
    anyhow::ensure!(lenses[0]["range"]["start"]["line"] == 0, "{lenses}");
    let actions = ask(21, "textDocument/codeAction")?;
    let titles: Vec<&str> = actions
        .as_array()
        .map_or_default(|all| all.iter().filter_map(|a| a["title"].as_str()).collect());
    anyhow::ensure!(
        titles == ["Verify file", "Generate F# tests", "Generate C# tests"],
        "{actions}"
    );
    for (index, language) in [(1, TargetLanguage::FSharp), (2, TargetLanguage::CSharp)] {
        let arguments = actions[index]["command"]["arguments"][0].clone();
        let params: GenerateTestsParams = serde_json::from_value(arguments)?;
        anyhow::ensure!(params.target_language == language, "{params:?}");
    }
    let again = ask(24, "textDocument/codeAction")?;
    anyhow::ensure!(again == actions, "{again}");
    let probes = std::fs::read_to_string(book.with_file_name("probes.log"))?;
    anyhow::ensure!(
        probes.lines().count() == 1,
        "code actions probe the tool once, not per request: {probes}"
    );
    let other = book.with_file_name("Other.muro");
    let uri = paths::native_path_to_uri(&other)?;
    let unknown = Request::new(
        RequestId::from(22),
        "textDocument/codeLens".to_owned(),
        json!({ "textDocument": { "uri": uri } }),
    );
    anyhow::ensure!(
        !host.answer_document(&unknown, runtime, sender),
        "an unverified file is the server's"
    );
    let csharp = book.with_file_name("Ledger.cs");
    let uri = paths::native_path_to_uri(&csharp)?;
    let code = Request::new(
        RequestId::from(23),
        "textDocument/codeLens".to_owned(),
        json!({ "textDocument": { "uri": uri } }),
    );
    anyhow::ensure!(
        !host.answer_document(&code, runtime, sender),
        "C# lenses stay with Roslyn"
    );

    Ok(())
}

#[cfg(unix)]
#[test]
fn save_verifies_edit_retires_and_close_keeps_the_result() -> anyhow::Result<()> {
    let runtime = runtime()?;
    let root = tempfile::tempdir()?;
    let (sender, receiver) = crossbeam_channel::unbounded();
    let muro = proving_muro(root.path())?;
    let mut host = VerifyHost::mount(
        &trusted_host(),
        root.path(),
        &with_muro(&muro.to_string_lossy()),
        &sender,
    );
    let book = root.path().join("Book.muro");
    std::fs::write(&book, "def ok : run Nat := 1\n")?;

    host.observe(&document("textDocument/didSave", &book)?, &runtime, &sender);
    let saved = loop {
        let report = state(&receiver)?;
        if report
            .files
            .first()
            .is_some_and(|f| f.freshness == Freshness::Current)
        {
            break report;
        }
    };
    anyhow::ensure!(saved.files.len() == 1, "{saved:?}");
    anyhow::ensure!(
        saved
            .files
            .first()
            .is_some_and(|f| f.verdict == Verdict::Proved),
        "the fake muro proves the book: {saved:?}"
    );

    lenses_and_actions(&mut host, &book, &runtime, &sender, &receiver)?;

    host.observe(
        &document("textDocument/didChange", &book)?,
        &runtime,
        &sender,
    );
    let edited = state(&receiver)?;
    anyhow::ensure!(
        edited
            .files
            .first()
            .is_some_and(|f| f.freshness == Freshness::Stale),
        "an edit retires the proof: {edited:?}"
    );

    host.observe(
        &document("textDocument/didClose", &book)?,
        &runtime,
        &sender,
    );
    anyhow::ensure!(
        receiver.recv_timeout(Duration::from_millis(300)).is_err(),
        "the edit re-sent problems nobody changed, or closing a tab changed something"
    );
    std::fs::remove_file(&book)?;
    host.observe(
        &document("textDocument/didClose", &book)?,
        &runtime,
        &sender,
    );
    let gone = state(&receiver)?;
    anyhow::ensure!(
        gone.files.is_empty(),
        "a deleted book is forgotten: {gone:?}"
    );
    let cleared = published(&receiver)?;
    anyhow::ensure!(cleared["diagnostics"] == json!([]), "{cleared}");

    host.configure(
        &config_verify::VerifyConfig {
            verify_on_save: false,
            ..with_muro(&muro.to_string_lossy())
        },
        true,
    );
    host.observe(&document("textDocument/didSave", &book)?, &runtime, &sender);
    anyhow::ensure!(
        receiver.recv_timeout(Duration::from_millis(500)).is_err(),
        "no save verification when off"
    );
    Ok(())
}

/// A refuted meet is an error naming both parties at the URI the editor opened,
/// however that URI spells the path; it outlives the tab and goes with the file, once.
#[cfg(unix)]
#[test]
fn refuted_meet_publishes_both_parties_until_the_file_is_deleted() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let real = paths::canonical_buf(temp.path()).context("canonical temp dir")?;
    let accented = real.join("Bücher und Beweise");
    std::fs::create_dir(&accented)?;
    let link = real.join("link");
    std::os::unix::fs::symlink(&accented, &link)?;
    for root in [real, accented, link] {
        refuted_meet_at(&root).with_context(|| root.display().to_string())?;
    }
    Ok(())
}

/// Save, inspect, close and delete a refuted book opened beneath `root`.
#[cfg(unix)]
fn refuted_meet_at(root: &Path) -> anyhow::Result<()> {
    let runtime = runtime()?;
    let (sender, receiver) = crossbeam_channel::unbounded();
    let muro = refuting_muro(root)?;
    let state = trusted_host();
    let mut host = VerifyHost::mount(&state, root, &with_muro(&muro.to_string_lossy()), &sender);
    let book = root.join("Book.muro");
    let text = "client\nserver\nmeet handshake\n";
    std::fs::write(&book, text)?;
    let uri = paths::native_path_to_uri(&book)?;
    state.vfs.open(uri.parse()?, 1, text.to_owned());

    host.observe(&document("textDocument/didSave", &book)?, &runtime, &sender);
    let shown = loop {
        let params = published(&receiver)?;
        if params["diagnostics"]
            .as_array()
            .is_some_and(|all| !all.is_empty())
        {
            break params;
        }
    };
    let party = |name: &str, line: u32| {
        json!({
            "location": { "uri": uri, "range": {
                "start": { "line": line, "character": 0 }, "end": { "line": line, "character": 6 } } },
            "message": name,
        })
    };
    let expected = json!({ "uri": uri, "diagnostics": [{
        "range": { "start": { "line": 2, "character": 4 }, "end": { "line": 2, "character": 8 } },
        "severity": 1,
        "code": "muro.meet",
        "source": "muro",
        "message": "sessions diverge",
        "relatedInformation": [party("Client (left)", 0), party("Server (right)", 1)],
    }] });
    anyhow::ensure!(shown == expected, "{shown}\nexpected {expected}");

    let close = document("textDocument/didClose", &book)?;
    host.observe(&close, &runtime, &sender);
    anyhow::ensure!(
        receiver.recv_timeout(Duration::from_millis(300)).is_err(),
        "the problem is still there when its tab is closed"
    );
    state.vfs.close(&uri.parse()?);
    std::fs::remove_file(&book)?;
    let deleted = Notification::new(
        "workspace/didChangeWatchedFiles".to_owned(),
        json!({ "changes": [{ "uri": uri, "type": 3 }] }),
    );
    host.observe(&deleted, &runtime, &sender);
    let cleared = published(&receiver)?;
    anyhow::ensure!(
        cleared == json!({ "uri": uri, "diagnostics": [] }),
        "{cleared}"
    );
    host.observe(&deleted, &runtime, &sender);
    anyhow::ensure!(
        !receiver.try_iter().any(|m| matches!(m, Message::Notification(ref n) if n.method == "textDocument/publishDiagnostics")),
        "a file the engine no longer holds is not cleared twice"
    );
    Ok(())
}

#[test]
fn untracked_source_files_emit_no_verify_notifications_on_edit_or_close() -> anyhow::Result<()> {
    let runtime = runtime()?;
    let root = tempfile::tempdir()?;
    let (sender, receiver) = crossbeam_channel::unbounded();
    let mut host = VerifyHost::mount(
        &trusted_host(),
        root.path(),
        &config_verify::VerifyConfig::default(),
        &sender,
    );
    for name in ["Untracked.cs", "Untracked.fs"] {
        let path = root.path().join(name);
        host.observe(
            &document("textDocument/didChange", &path)?,
            &runtime,
            &sender,
        );
        host.observe(
            &document("textDocument/didClose", &path)?,
            &runtime,
            &sender,
        );
    }
    anyhow::ensure!(
        receiver.try_iter().next().is_none(),
        "untracked source edit/close must not push lspVerify/stateChanged"
    );
    Ok(())
}
