//! A hot reload changes the running program's baseline, so nothing that ends a
//! query may end it: the editor would discard an update the compiler made, or
//! never learn that its commit landed. [DEBUG-FEATURES-HOT-RELOAD] (#237)

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use lsp_server::{Message, Request};
use serde_json::{Value, json};

use crate::config::DiagnosticsConfig;
use crate::host_state::Host;
use crate::pull_diagnostics::requests::Requests;
use crate::sidecar::fake_compiler::{Answers, Fake, empty, holding};
use crate::tree_sitter_parse::LangId;

/// What the compiler hears for a hot reload.
const HEARD: &str = "debug/hotReload";
/// How long the client stream is watched for an answer that must not arrive.
const QUIET: Duration = Duration::from_millis(200);
/// How long handing a request over may hold the loop.
const PROMPT: Duration = Duration::from_secs(2);
/// How long an answer may take once nothing holds it.
const PATIENCE: Duration = Duration::from_secs(20);
/// The steps of one debug session, in the order the editor sends them.
const STEPS: [&str; 5] = ["start", "update", "commit", "discard", "end"];

/// The sidecar's view of one step: its action and the session it names.
type Step = (
    String,
    Option<String>,
    Option<String>,
    Option<Vec<String>>,
    Option<Vec<(String, String)>>,
);

/// A compiler that answers each step with the step's own name as its status.
fn echoing() -> Answers {
    std::sync::Arc::new(|method, heard| {
        let asked = heard.last().filter(|_| method == HEARD);
        let step = asked.and_then(|(_, payload)| rmp_serde::from_slice::<Step>(payload).ok());
        let Some((action, ..)) = step else {
            return empty();
        };
        let none: [&str; 0] = [];
        let delta = [("module", "metadata", "il", "pdb")];
        rmp_serde::to_vec(&(action, "session", "App", delta, none)).unwrap_or_default()
    })
}

/// One step's request, as the editor sends it.
fn step(id: i32, action: &str) -> Request {
    Request {
        id: id.into(),
        method: crate::hot_reload::METHOD.to_owned(),
        params: json!({"action": action, "sessionId": "session"}),
    }
}

/// The next answer: its ID, and its status or its error's message.
fn answer(client: &crossbeam_channel::Receiver<Message>) -> Result<(String, String)> {
    let Message::Response(answer) = client.recv_timeout(PATIENCE).context("no reply arrived")?
    else {
        anyhow::bail!("expected a response");
    };
    let status = match answer.response_result {
        Ok(value) => value
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Err(error) => Some(format!("failed: {}", error.message)),
    };
    Ok((answer.id.to_string(), status.context("a status")?))
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_reload_or_a_cancellation_never_ends_a_hot_reload_and_its_steps_run_in_order() -> Result<()> {
    let host = Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (sender, client) = crossbeam_channel::unbounded();
    let (faults, began, release) = holding(HEARD);
    let fake = Fake::connect_faulting(&host, &runtime, LangId::CSharp, echoing(), faults);
    let engines = [Some(&fake.manager), None];
    crate::pull_diagnostics::state::initialize(
        &host,
        &serde_json::from_value(json!({"textDocument": {"diagnostic": {}}}))?,
        &DiagnosticsConfig::default(),
        &runtime,
        engines,
        sender.clone(),
    )?;
    let requests = Requests::new(&host, &runtime, [None, engines[0]], sender.clone());
    let ingress = requests.cancellation_handle();
    let mark = fake.mark()?;

    // Every step leaves the loop at once, while the compiler holds the first.
    let started = Instant::now();
    for (id, action) in (1_i32..).zip(STEPS) {
        let request = step(id, action);
        Requests::observe(&host, &ingress, &request)?;
        let taken = requests.dispatch(&host, &request, &runtime, || None)?
            || super::take(&host, request, runtime.handle(), &sender, engines).is_none();
        assert!(taken, "{action} leaves the loop");
    }
    assert!(started.elapsed() < PROMPT, "and the loop is free at once");
    began
        .recv_timeout(PATIENCE)
        .context("the first step runs")?;

    // The user opens another solution, and the client gives every step up.
    let open = Request {
        id: 90.into(),
        method: "sharplsp/loadSolution".to_owned(),
        params: json!({"solutionPath": "/work/Other.sln"}),
    };
    Requests::observe(&host, &ingress, &open)?;
    for id in (1_i32..).take(STEPS.len()) {
        requests.cancel(&json!({"id": id}));
    }
    let early = client.recv_timeout(QUIET);
    assert!(early.is_err(), "no step was ended: {early:?}");

    // Each step still answers what the compiler did, one at a time, in order.
    for (id, action) in (1_i32..).zip(STEPS) {
        release.send(())?;
        let expected = (id.to_string(), action.to_owned());
        assert_eq!(answer(&client)?, expected, "{action} answers");
        let heard = fake.since(mark, HEARD)?;
        let nth = heard.get(usize::try_from(id - 1)?);
        let turn: Step = rmp_serde::from_slice(nth.context("heard")?)?;
        assert_eq!(turn.0, action, "the compiler heard {action} in its turn");
    }
    assert_eq!(fake.since(mark, HEARD)?.len(), STEPS.len(), "each once");
    assert!(client.recv_timeout(QUIET).is_err(), "each answers once");
    Ok(())
}
