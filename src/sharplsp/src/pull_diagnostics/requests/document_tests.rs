//! Every compiler-backed document query leaves the input loop: while a
//! compiler holds one of them, the loop keeps reading, and the answer, a
//! cancellation or the loop's own syntax answer still reaches the client under
//! the request's ID. [SHARPLSP-ARCHITECTURE-ROUTING] (#237)

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result};
use lsp_server::{Message, Request, Response};
use serde_json::{Value, json};

use super::Requests;
use crate::config::DiagnosticsConfig;
use crate::host_state::Host;
use crate::sidecar::fake_compiler::{Answers, Fake, empty};
use crate::tree_sitter_parse::LangId;

/// How long a held compiler waits for its release, and a reply for its request.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long the client stream is watched for an answer that must not arrive.
const QUIET: Duration = Duration::from_millis(150);

/// The compiler requests the extension's own queries make.
const HELD: [&str; 2] = ["workspace/targetFramework", "project/compileItems"];

/// The release of a held compiler: one message lets one answer go.
type Release = mpsc::Sender<()>;

/// The compiler's wire answer to each document query.
fn wire(method: &str) -> Vec<u8> {
    let symbol = (
        ("render", "Function", 2_u32, 0_u32, 4_u32, 9_u32),
        (2_u32, 4_u32, 2_u32, 10_u32),
        Vec::<u8>::new(),
    );
    let flat = (
        symbol.0.0, symbol.0.1, symbol.0.2, symbol.0.3, symbol.0.4, symbol.0.5, symbol.1.0,
        symbol.1.1, symbol.1.2, symbol.1.3, symbol.2,
    );
    let encoded = match method {
        "textDocument/documentSymbol" => rmp_serde::to_vec(&vec![flat]),
        "textDocument/foldingRange" => rmp_serde::to_vec(&vec![(1_u32, 3_u32), (5, 8)]),
        "textDocument/selectionRange" => {
            rmp_serde::to_vec(&vec![(vec![(0_u32, 4_u32, 0_u32, 9_u32), (0, 0, 2, 0)],)])
        }
        "textDocument/prepareRename" => {
            rmp_serde::to_vec(&(true, 7_u32, 4_u32, 7_u32, 9_u32, "total"))
        }
        "workspace/targetFramework" => {
            rmp_serde::to_vec(&(Some("net10.0"), vec!["net10.0", "net472"], Some("App")))
        }
        "project/compileItems" => rmp_serde::to_vec(&vec!["/x/First.fs", "/x/Last.fs"]),
        "textDocument/linkedEditingRange" => rmp_serde::to_vec(&(Vec::<u8>::new(),)),
        _ => return empty(),
    };
    encoded.unwrap_or_default()
}

/// A compiler that answers every document query from [`wire`], each only once
/// its release arrives.
fn held() -> (Answers, Release) {
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let answers: Answers = Arc::new(move |method, _| {
        if crate::semantic::requests::document::owns(method) || HELD.contains(&method) {
            let _released = released
                .lock()
                .map(|gate| gate.recv_timeout(PATIENCE).is_ok());
        }
        wire(method)
    });
    (answers, release)
}

/// A document of this test, by its file name.
fn document(name: &str) -> Result<String> {
    let path = std::env::temp_dir().join("sharplsp-loop-free").join(name);
    Ok(crate::paths::path_to_lsp_uri(&path.to_string_lossy())?
        .as_str()
        .to_owned())
}

/// The document queries, each with the answer the client must receive.
fn queries() -> Result<Vec<(Request, Value)>> {
    let (fsharp, razor, csharp) = (
        document("Library.fs")?,
        document("Page.razor")?,
        document("Program.cs")?,
    );
    let at =
        |uri: &str| json!({"textDocument": {"uri": uri}, "position": {"line": 7, "character": 5}});
    let range = |a: u32, b: u32, c: u32, d: u32| json!({"start": {"line": a, "character": b}, "end": {"line": c, "character": d}});
    let request = |id: i32, method: &str, params: Value| Request {
        id: id.into(),
        method: method.to_owned(),
        params,
    };
    Ok(vec![
        (
            request(
                9,
                "sharplsp/adjacentMember",
                json!({"textDocument": {"uri": fsharp}, "position": {"line": 0, "character": 0},
                    "direction": "next"}),
            ),
            json!({"position": {"line": 2, "character": 4}}),
        ),
        (
            request(
                1,
                "textDocument/documentSymbol",
                json!({"textDocument": {"uri": fsharp}}),
            ),
            json!([{"name": "render", "kind": 12, "range": range(2, 0, 4, 9),
                "selectionRange": range(2, 4, 2, 10), "children": []}]),
        ),
        (
            request(
                2,
                "textDocument/foldingRange",
                json!({"textDocument": {"uri": razor}}),
            ),
            json!([{"startLine": 1, "endLine": 3}, {"startLine": 5, "endLine": 8}]),
        ),
        (
            request(
                3,
                "textDocument/selectionRange",
                json!({"textDocument": {"uri": razor}, "positions": [{"line": 0, "character": 5}]}),
            ),
            json!([{"range": range(0, 4, 0, 9), "parent": {"range": range(0, 0, 2, 0)}}]),
        ),
        (
            request(4, "textDocument/linkedEditingRange", at(&razor)),
            Value::Null,
        ),
        (
            request(5, "textDocument/prepareRename", at(&csharp)),
            json!({"range": range(7, 4, 7, 9), "placeholder": "total"}),
        ),
        (
            request(
                7,
                "sharplsp/targetFramework",
                json!({"textDocument": {"uri": csharp}}),
            ),
            json!({"active": "net10.0", "available": ["net10.0", "net472"], "project": "App"}),
        ),
        (
            request(
                8,
                "sharplsp/project/compileItems",
                json!({"projectPath": "/x/App.fsproj"}),
            ),
            json!({"items": ["/x/First.fs", "/x/Last.fs"]}),
        ),
    ])
}

/// The next message on the client stream, as a response.
fn reply(client: &crossbeam_channel::Receiver<Message>) -> Result<Response> {
    match client.recv_timeout(PATIENCE).context("no reply arrived")? {
        Message::Response(response) => Ok(response),
        other => anyhow::bail!("expected a response, got {other:?}"),
    }
}

/// A host with a diagnostics session, its held C# and F# compilers and the
/// dispatcher the input loop hands requests to.
struct Loop {
    host: Host,
    runtime: tokio::runtime::Runtime,
    requests: Requests,
    client: crossbeam_channel::Receiver<Message>,
    release: Release,
    /// The compilers stay connected for the test's length.
    compilers: [Fake; 2],
}

impl Loop {
    fn start() -> Result<Self> {
        let host = Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let (answers, release) = held();
        let csharp = Fake::connect(&host, &runtime, Arc::clone(&answers));
        let fsharp = Fake::connect_as(&host, &runtime, LangId::FSharp, answers);
        let capabilities = serde_json::from_value(json!({"textDocument": {"diagnostic": {}}}))?;
        let (sender, client) = crossbeam_channel::unbounded();
        let engines = [Some(&csharp.manager), Some(&fsharp.manager)];
        let config = DiagnosticsConfig::default();
        crate::pull_diagnostics::state::initialize(
            &host,
            &capabilities,
            &config,
            &runtime,
            engines,
            sender.clone(),
        )?;
        let engines = [Some(&fsharp.manager), Some(&csharp.manager)];
        let requests = Requests::new(&host, &runtime, engines, sender);
        Ok(Self {
            host,
            runtime,
            requests,
            client,
            release,
            compilers: [csharp, fsharp],
        })
    }

    /// Hand `request` over as the input loop does; whether it left the loop.
    fn hand_over(&self, request: &Request, settled: Option<Result<Value>>) -> Result<bool> {
        self.requests
            .dispatch(&self.host, request, &self.runtime, || settled)
    }
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_held_compiler_never_holds_the_loop_and_each_document_query_still_answers() -> Result<()> {
    let input = Loop::start()?;
    for (request, expected) in queries()? {
        let method = request.method.clone();
        assert!(
            input.hand_over(&request, None)?,
            "{method} leaves the input loop"
        );
        assert!(
            input.client.recv_timeout(QUIET).is_err(),
            "{method} has no answer while its compiler is held"
        );
        input.release.send(())?;
        let answered = reply(&input.client)?;
        assert_eq!(answered.id, request.id, "{method} answers under its own ID");
        assert_eq!(
            answered.response_result.ok(),
            Some(expected),
            "{method} answers what its compiler found"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_held_document_query_is_cancelled_at_once_and_answers_once() -> Result<()> {
    let input = Loop::start()?;
    let symbols = Request {
        id: 41.into(),
        method: "textDocument/documentSymbol".to_owned(),
        params: json!({"textDocument": {"uri": document("Held.fs")?}}),
    };
    assert!(input.hand_over(&symbols, None)?);
    assert!(input.client.recv_timeout(QUIET).is_err(), "still held");
    input.requests.cancel(&json!({"id": 41}));
    let cancelled = reply(&input.client)?;
    assert_eq!(cancelled.id, symbols.id);
    let error = cancelled.response_result.err().context("an answer")?;
    assert_eq!(error.code, -32800, "the client's cancellation answers");
    input.release.send(())?;

    assert!(
        input.client.recv_timeout(QUIET).is_err(),
        "each request answers exactly once"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn the_loops_own_syntax_answer_and_failure_reply_without_asking_a_compiler() -> Result<()> {
    let input = Loop::start()?;
    let methods = [
        "textDocument/documentSymbol",
        "textDocument/foldingRange",
        "textDocument/selectionRange",
        "textDocument/linkedEditingRange",
    ];
    let mark = input.compilers.each_ref().map(Fake::mark);
    for (id, method) in (60_i32..).zip(methods) {
        let request = Request {
            id: id.into(),
            method: method.to_owned(),
            params: json!({"textDocument": {"uri": document("Program.cs")?}}),
        };
        let outline = json!([{"from": method}]);
        assert!(input.hand_over(&request, Some(Ok(outline.clone())))?);
        let answered = reply(&input.client)?;
        assert_eq!(answered.id, request.id, "{method}");
        assert_eq!(answered.response_result.ok(), Some(outline), "{method}");

        let failing = Request {
            id: (id + 100).into(),
            ..request
        };
        let failure = anyhow::anyhow!("document not open").context("no syntax tree");
        assert!(input.hand_over(&failing, Some(Err(failure)))?);
        let failed = reply(&input.client)?;
        assert_eq!(failed.id, failing.id, "{method}");
        let error = failed.response_result.err().context("an answer")?;
        assert_eq!(error.code, -32603, "{method} fails as an internal error");
        assert_eq!(error.message, "no syntax tree: document not open");
    }
    for (compiler, mark) in input.compilers.iter().zip(mark) {
        let asked = methods
            .iter()
            .map(|method| compiler.since(mark.as_ref().map_or(0, |mark| *mark), method))
            .collect::<Result<Vec<_>>>()?;
        assert!(
            asked.iter().all(Vec::is_empty),
            "a settled answer asks no compiler"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_workspace_symbol_search_leaves_the_loop_holds_no_document_and_finds_both_languages()
-> Result<()> {
    let input = Loop::start()?;
    let (fsharp, csharp) = (document("Library.fs")?, document("Renderer.cs")?);
    let (fsharp, csharp): (lsp_types::Uri, lsp_types::Uri) = (fsharp.parse()?, csharp.parse()?);
    let vfs = &input.host.vfs;
    vfs.open(
        fsharp.clone(),
        1,
        "module Library\nlet render x = x\n".to_owned(),
    );
    let source = "class Renderer { void Render() {} int unrelated; }";
    vfs.open(csharp.clone(), 1, source.to_owned());

    let search = Request {
        id: 80.into(),
        method: "workspace/symbol".to_owned(),
        params: json!({"query": "rend"}),
    };
    assert!(
        input.hand_over(&search, None)?,
        "the search leaves the loop"
    );
    assert!(input.client.recv_timeout(QUIET).is_err(), "F# is held");

    // The loop keeps taking edits of the very documents being searched.
    let (edited, changed) = (input.host.clone(), mpsc::channel());
    let (first, second) = (fsharp.clone(), csharp.clone());
    drop(std::thread::spawn(move || {
        edited.vfs.change(&first, 2, "module Library\n".to_owned());
        edited.vfs.change(&second, 2, "class Later {}".to_owned());
        let _sent = changed.0.send(());
    }));
    let free = changed.1.recv_timeout(PATIENCE);
    assert!(
        free.is_ok(),
        "no document is locked while the compiler answers"
    );

    input.release.send(())?;
    let answered = reply(&input.client)?;
    assert_eq!(answered.id, search.id);
    let found = answered.response_result.ok().context("an answer")?;
    let mut names: Vec<(String, String)> = found
        .as_array()
        .context("a list of symbols")?
        .iter()
        .filter_map(|symbol| {
            let name = symbol.get("name")?.as_str()?.to_owned();
            let uri = symbol.pointer("/location/uri")?.as_str()?.to_owned();
            Some((name, uri))
        })
        .collect();
    names.sort();
    let (fsharp, csharp) = (fsharp.as_str().to_owned(), csharp.as_str().to_owned());
    assert_eq!(
        names,
        [
            ("Render".to_owned(), csharp.clone()),
            ("Renderer".to_owned(), csharp),
            ("render".to_owned(), fsharp),
        ],
        "the C# tree and the F# compiler both answer, and only what matches"
    );

    // A newer keystroke cancels the search in flight at once.
    let stale = Request {
        id: 81.into(),
        ..search
    };
    assert!(input.hand_over(&stale, None)?);
    input.requests.cancel(&json!({"id": 81}));
    let cancelled = reply(&input.client)?;
    let error = cancelled.response_result.err().context("an answer")?;
    assert_eq!((cancelled.id, error.code), (81.into(), -32800));
    input.release.send(())?;
    Ok(())
}

/// A solution switch or a rescan ends the attempt in flight, never the query:
/// the user's search, rename step or outline is asked again. Its own document's
/// change ends none of them either.
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_reload_after_an_edit_loses_no_document_query() -> Result<()> {
    let open = Request {
        id: 200.into(),
        method: "sharplsp/loadSolution".to_owned(),
        params: json!({"solutionPath": "/x/Other.sln"}),
    };
    for (request, expected) in queries()? {
        let (input, method) = (Loop::start()?, request.method.clone());
        let ingress = input.requests.cancellation_handle();
        Requests::observe(&input.host, &ingress, &request)?;
        assert!(input.hand_over(&request, None)?, "{method} leaves the loop");
        assert!(
            input.client.recv_timeout(QUIET).is_err(),
            "{method} is held"
        );
        if let Some(uri) = crate::dispatch::extract_document_uri(&request) {
            let edit = lsp_server::Notification {
                method: "textDocument/didChange".to_owned(),
                params: json!({"textDocument": {"uri": uri.as_str(), "version": 2}}),
            };
            Requests::changed(&input.host, &ingress, &edit);
        }
        Requests::observe(&input.host, &ingress, &open)?;
        let early = input.client.recv_timeout(QUIET);
        assert!(early.is_err(), "{method} was given up: {early:?}");
        // The attempt that was ended, then the one that asked again.
        input.release.send(())?;
        input.release.send(())?;
        let answered = reply(&input.client)?;
        assert_eq!(answered.id, request.id, "{method} answers under its own ID");
        let found = answered.response_result.ok();
        assert_eq!(found, Some(expected), "{method} answers after the reload");
    }
    Ok(())
}

/// Answers for the responsive compiler in the busy-compiler isolation test.
fn responsive_answers(free_path: String) -> Answers {
    Arc::new(move |method, payload| match method {
        "textDocument/hover" => rmp_serde::to_vec(&Some((
            "val answer: int",
            Some(1_u32),
            Some(4_u32),
            Some(1_u32),
            Some(10_u32),
        )))
        .unwrap_or_default(),
        "textDocument/definition" => {
            // Line 9 tests an empty primary answer so fallback never stalls on the held engine.
            let last_payload = payload
                .last()
                .map_or(&[][..], |(_, bytes)| bytes.as_slice());
            let req: Result<(String, u32, u32), _> = rmp_serde::from_slice(last_payload);
            if req.is_ok_and(|(_, line, _)| line == 9) {
                rmp_serde::to_vec(&(Vec::<(String, u32, u32, u32, u32)>::new(),))
                    .unwrap_or_default()
            } else {
                rmp_serde::to_vec(&(vec![(free_path.clone(), 1_u32, 4_u32, 1_u32, 10_u32)],))
                    .unwrap_or_default()
            }
        }
        "workspace/csharpBuffers" => rmp_serde::to_vec("ok").unwrap_or_default(),
        _ => empty(),
    })
}

/// Probe hover, hit definition, and empty definition on `free_uri` while the
/// other compiler stays held; unblocks `release_tx` on timeout so nothing hangs.
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn assert_prompt_answers(
    host: &Host,
    requests: &Requests,
    runtime: &tokio::runtime::Runtime,
    client: &crossbeam_channel::Receiver<Message>,
    release_tx: &mpsc::Sender<()>,
    free_uri: &str,
    hold_csharp: bool,
) -> Result<()> {
    for (id, method, line) in [
        (501, "textDocument/hover", 1),
        (502, "textDocument/definition", 1),
        (503, "textDocument/definition", 9),
    ] {
        let req = Request {
            id: id.into(),
            method: method.to_owned(),
            params: json!({
                "textDocument": { "uri": free_uri },
                "position": { "line": line, "character": 4 }
            }),
        };
        assert!(requests.dispatch(host, &req, runtime, || None)?);
        let received = client.recv_timeout(Duration::from_secs(2));
        if received.is_err() {
            let _unblocked = release_tx.send(());
        }
        let Message::Response(resp) = received.with_context(|| {
            format!("{method} (line {line}) stalled while other compiler was held (hold_csharp={hold_csharp})")
        })?
        else {
            anyhow::bail!("expected response for {method}");
        };
        assert_eq!(resp.id, id.into(), "{method} answered under its own ID");
        let val = resp.response_result.ok().context("expected ok result")?;
        if method == "textDocument/hover" {
            assert!(val.to_string().contains("val answer: int"), "hover: {val}");
        } else if line == 1 {
            assert!(val.as_array().is_some_and(|a| !a.is_empty()), "def: {val}");
        } else {
            assert!(
                val.is_null(),
                "empty def must stay null without stalling: {val}"
            );
        }
    }
    Ok(())
}

/// Verify hover, hit definition, and empty definition on `free_uri` all answer
/// promptly while the other compiler is held inside `textDocument/references`.
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn assert_other_language_responsive(
    hold_csharp: bool,
    held_uri: &str,
    free_uri: &str,
    free_path: &str,
) -> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let entered_tx = Mutex::new(entered_tx);
    let held_answers: Answers = Arc::new(move |method, _| {
        if method == "textDocument/references" {
            drop(entered_tx.lock().map(|tx| tx.send(())));
            drop(release_rx.lock().map(|rx| rx.recv_timeout(PATIENCE)));
            return rmp_serde::to_vec(&(Vec::<(String, u32, u32, u32, u32)>::new(),))
                .unwrap_or_default();
        }
        empty()
    });
    let free_answers = responsive_answers(free_path.to_owned());

    let (csharp, fsharp) = if hold_csharp {
        (
            Fake::connect(&host, &runtime, held_answers),
            Fake::connect_as(&host, &runtime, LangId::FSharp, free_answers),
        )
    } else {
        (
            Fake::connect(&host, &runtime, free_answers),
            Fake::connect_as(&host, &runtime, LangId::FSharp, held_answers),
        )
    };
    drop(csharp.manager.begin_workspace_open(None));
    csharp.manager.mark_workspace_open_finished();
    drop(fsharp.manager.begin_workspace_open(None));
    fsharp.manager.mark_workspace_open_finished();
    let (sender, client) = crossbeam_channel::unbounded();
    let capabilities = serde_json::from_value(json!({"textDocument": {"diagnostic": {}}}))?;
    crate::pull_diagnostics::state::initialize(
        &host,
        &capabilities,
        &DiagnosticsConfig::default(),
        &runtime,
        [Some(&csharp.manager), Some(&fsharp.manager)],
        sender.clone(),
    )?;
    let requests = Requests::new(
        &host,
        &runtime,
        [Some(&fsharp.manager), Some(&csharp.manager)],
        sender,
    );

    let refs = Request {
        id: 500.into(),
        method: "textDocument/references".to_owned(),
        params: json!({
            "textDocument": { "uri": held_uri },
            "position": { "line": 2, "character": 4 },
            "context": { "includeDeclaration": true }
        }),
    };
    assert!(requests.dispatch(&host, &refs, &runtime, || None)?);
    assert!(
        entered_rx.recv_timeout(Duration::from_secs(3)).is_ok(),
        "held compiler received references (hold_csharp={hold_csharp})"
    );

    assert_prompt_answers(
        &host,
        &requests,
        &runtime,
        &client,
        &release_tx,
        free_uri,
        hold_csharp,
    )?;
    let _unblocked = release_tx.send(());
    assert_eq!(reply(&client)?.id, 500.into());
    drop((csharp, fsharp));
    Ok(())
}

/// While one compiler is held inside `textDocument/references`, the other
/// language's hover and definition (both hit and empty) must answer promptly,
/// in both directions (C# held → F# answers; F# held → C# answers) (#237).
#[test]
fn a_busy_compiler_never_blocks_the_other_languages_hover_or_definition() -> Result<()> {
    let fsharp_uri = document("Library.fs")?;
    let csharp_uri = document("Program.cs")?;
    let fsharp_path = crate::paths::uri_to_path(&fsharp_uri)?;
    let csharp_path = crate::paths::uri_to_path(&csharp_uri)?;
    assert_other_language_responsive(true, &csharp_uri, &fsharp_uri, &fsharp_path)?;
    assert_other_language_responsive(false, &fsharp_uri, &csharp_uri, &csharp_path)?;
    Ok(())
}
