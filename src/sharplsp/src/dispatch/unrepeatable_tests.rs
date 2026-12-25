//! Requests a compiler can answer only once, so nothing that ends a query may
//! end one, and none is asked twice. A hot reload changes the running program's
//! baseline: the editor would discard an update the compiler made, or never
//! learn that its commit landed. A code action is given out once, and a
//! completion item is a place in the last list offered: asked again, the first
//! is refused and the second answers from another list.
//! [DEBUG-FEATURES-HOT-RELOAD] [SHARPLSP-ARCHITECTURE-ROUTING] (#237)

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use lsp_server::{Message, Request, Response};
use lspkit_server::CancellationHandle;
use serde_json::{Value, json};

use crate::config::DiagnosticsConfig;
use crate::host_state::Host;
use crate::pull_diagnostics::requests::Requests;
use crate::sidecar::fake_compiler::{Answers, Fake, Fault, Faults, empty, holding};
use crate::tree_sitter_parse::LangId;

/// What the compiler hears for a hot reload.
const HEARD: &str = "debug/hotReload";
/// Offers a completion list.
const OFFERS: &str = "textDocument/completion";
/// Resolves an item of the last list offered.
const RESOLVES_ITEM: &str = "completionItem/resolve";
/// Resolves an action that was offered, once.
const RESOLVES_ACTION: &str = "codeAction/resolve";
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

/// The C# compiler, the dispatcher and the client stream of one editor session.
struct Session {
    /// The root of the host state.
    host: Host,
    /// Runs the requests.
    runtime: tokio::runtime::Runtime,
    /// The compiler the requests reach.
    fake: Fake,
    /// The dispatcher whose queries a reload or a cancellation ends.
    requests: Requests,
    /// The protocol reader's side of it.
    ingress: CancellationHandle,
    /// Where answers go out.
    sender: crossbeam_channel::Sender<Message>,
    /// Where the client reads them.
    client: crossbeam_channel::Receiver<Message>,
}

impl Session {
    /// A session whose compiler answers from `answers` and fails as `faults` says.
    fn start(answers: Answers, faults: Faults) -> Result<Self> {
        let (host, runtime) = (Host::default(), tokio::runtime::Runtime::new()?);
        let (sender, client) = crossbeam_channel::unbounded();
        let fake = Fake::connect_faulting(&host, &runtime, LangId::CSharp, answers, faults);
        let csharp = Some(&fake.manager);
        crate::pull_diagnostics::state::initialize(
            &host,
            &serde_json::from_value(json!({"textDocument": {"diagnostic": {}}}))?,
            &DiagnosticsConfig::default(),
            &runtime,
            [csharp, None],
            sender.clone(),
        )?;
        let requests = Requests::new(&host, &runtime, [None, csharp], sender.clone());
        let ingress = requests.cancellation_handle();
        Ok(Self {
            host,
            runtime,
            fake,
            requests,
            ingress,
            sender,
            client,
        })
    }

    /// Hand a request over as the protocol reader and the input loop do;
    /// whether it left the loop.
    fn hand_over(&self, id: i32, method: &str, params: Value) -> Result<bool> {
        let request = Request {
            id: id.into(),
            method: method.to_owned(),
            params,
        };
        Requests::observe(&self.host, &self.ingress, &request)?;
        let (host, runtime) = (&self.host, &self.runtime);
        let dispatched = self.requests.dispatch(host, &request, runtime, || None)?;
        let engines = [Some(&self.fake.manager), None];
        let handle = runtime.handle();
        Ok(dispatched || super::take(host, request, handle, &self.sender, engines).is_none())
    }

    /// The user opens another solution, and the client gives `ids` up.
    fn reloads_and_cancels(&self, ids: impl Iterator<Item = i32>) -> Result<()> {
        let open = Request {
            id: 90.into(),
            method: "sharplsp/loadSolution".to_owned(),
            params: json!({"solutionPath": "/work/Other.sln"}),
        };
        Requests::observe(&self.host, &self.ingress, &open)?;
        for id in ids {
            self.requests.cancel(&json!({"id": id}));
        }
        Ok(())
    }

    /// The next answer.
    fn answer(&self) -> Result<Response> {
        match self.client.recv_timeout(PATIENCE).context("no reply")? {
            Message::Response(answer) => Ok(answer),
            other => anyhow::bail!("expected a response, got {other:?}"),
        }
    }

    /// Whether nothing reaches the client for a while.
    fn quiet(&self) -> bool {
        self.client.recv_timeout(QUIET).is_err()
    }
}

/// The status a step answered, or its error's message.
fn status(answer: Response) -> Result<String> {
    match answer.response_result {
        Ok(value) => Ok(value
            .get("status")
            .and_then(Value::as_str)
            .context("a status")?
            .to_owned()),
        Err(error) => Ok(format!("failed: {}", error.message)),
    }
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_reload_or_a_cancellation_never_ends_a_hot_reload_and_its_steps_run_in_order() -> Result<()> {
    let (faults, began, release) = holding(HEARD);
    let session = Session::start(echoing(), faults)?;
    let mark = session.fake.mark()?;

    // Every step leaves the loop at once, while the compiler holds the first.
    let started = Instant::now();
    for (id, action) in (1_i32..).zip(STEPS) {
        let step = json!({"action": action, "sessionId": "session"});
        let taken = session.hand_over(id, crate::hot_reload::METHOD, step)?;
        assert!(taken, "{action} leaves the loop");
    }
    assert!(started.elapsed() < PROMPT, "and the loop is free at once");
    began
        .recv_timeout(PATIENCE)
        .context("the first step runs")?;
    session.reloads_and_cancels((1_i32..).take(STEPS.len()))?;
    assert!(session.quiet(), "no step was ended");

    // Each step still answers what the compiler did, one at a time, in order.
    for (id, action) in (1_i32..).zip(STEPS) {
        release.send(())?;
        let answer = session.answer()?;
        assert_eq!(answer.id, id.into(), "{action} answers in its turn");
        assert_eq!(status(answer)?, action, "{action} answers");
        let heard = session.fake.since(mark, HEARD)?;
        let nth = heard.get(usize::try_from(id - 1)?);
        let turn: Step = rmp_serde::from_slice(nth.context("heard")?)?;
        assert_eq!(turn.0, action, "the compiler heard {action} in its turn");
    }
    let heard = session.fake.since(mark, HEARD)?;
    assert_eq!(heard.len(), STEPS.len(), "each once");
    assert!(session.quiet(), "each answers once");
    Ok(())
}

/// The document the user edits.
fn document() -> Result<String> {
    let path = std::env::temp_dir().join("Program.cs");
    Ok(crate::paths::path_to_lsp_uri(&path.to_string_lossy())?.to_string())
}

/// A compiler that numbers completion items through all its lists, as the
/// shipped ones do: item `n` needs `using Item<n>`.
fn answering_by_number() -> Answers {
    std::sync::Arc::new(|method, heard| {
        let asked = heard.iter().rev().find(|(name, _)| name == RESOLVES_ITEM);
        let (RESOLVES_ITEM, Some((_, payload))) = (method, asked) else {
            return empty();
        };
        let item: (String, i64) = rmp_serde::from_slice(payload).unwrap_or_default();
        let using = (
            0_u32,
            0_u32,
            0_u32,
            0_u32,
            format!("using Item{};\n", item.1),
        );
        rmp_serde::to_vec(&(vec![using],)).unwrap_or_default()
    })
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_chosen_completion_is_resolved_from_the_list_it_came_from_whatever_reloads() -> Result<()> {
    let (faults, began, release) = holding(RESOLVES_ITEM);
    let session = Session::start(answering_by_number(), faults)?;
    let at = json!({"textDocument": {"uri": document()?}, "position": {"line": 0, "character": 0}});
    // A session that listed for days is past what 32 bits hold.
    let item = json!({"label": "Console", "data": {"file_path": "/work/Program.cs", "index": 3_000_000_000_i64}});

    // The user takes an item of the first list, and the compiler is on it.
    assert!(session.hand_over(1, OFFERS, at.clone())?);
    assert_eq!(session.answer()?.id, 1.into(), "the first list");
    let started = Instant::now();
    assert!(session.hand_over(2, RESOLVES_ITEM, item.clone())?);
    assert!(started.elapsed() < PROMPT, "the loop is free at once");
    began.recv_timeout(PATIENCE).context("the resolve runs")?;

    // Another solution opens, the client gives the item up, the user types on.
    session.reloads_and_cancels(std::iter::once(2))?;
    assert!(session.hand_over(3, OFFERS, at)?);
    assert!(session.quiet(), "the resolve was neither ended nor passed");
    release.send(())?;

    // The compiler was asked for the very item the user chose.
    let resolved = session.answer()?;
    assert_eq!(resolved.id, 2.into(), "the resolve answers first");
    let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}});
    let mut expected = item;
    expected["additionalTextEdits"] =
        json!([{"range": range, "newText": "using Item3000000000;\n"}]);
    assert_eq!(resolved.response_result.ok(), Some(expected));
    assert_eq!(session.answer()?.id, 3.into(), "then the second list");
    let asked = session.fake.since(0, RESOLVES_ITEM)?;
    assert_eq!(asked.len(), 1, "the compiler was asked once");
    assert!(session.quiet(), "each answers once");
    Ok(())
}

/// A compiler whose every code action replaces the first five characters.
fn replacing_with_var(file: String) -> Answers {
    std::sync::Arc::new(move |method, _| {
        if method != RESOLVES_ACTION {
            return empty();
        }
        let edits = vec![(0_u32, 0_u32, 0_u32, 5_u32, "var")];
        rmp_serde::to_vec(&(vec![(&file, edits)],)).unwrap_or_default()
    })
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture errors"
)]
fn a_chosen_code_action_is_applied_whatever_reloads_and_a_refusal_says_why() -> Result<()> {
    let (held, began, release) = holding(RESOLVES_ACTION);
    let given = std::sync::atomic::AtomicBool::new(false);
    // The compiler gives an action out once; a second ask is refused.
    let faults: Faults = std::sync::Arc::new(move |method, payload| {
        let again = method == RESOLVES_ACTION && given.swap(true, Ordering::AcqRel);
        let refusal = || Fault::Refuse("the code action is no longer available".to_owned());
        again.then(refusal).or_else(|| held(method, payload))
    });
    let uri = document()?;
    let file = crate::paths::uri_to_path(&uri)?;
    let session = Session::start(replacing_with_var(file), faults)?;
    let chosen = json!({"title": "Use var", "data": {"id": 5, "uri": uri}});
    assert!(session.hand_over(1, RESOLVES_ACTION, chosen)?);
    began
        .recv_timeout(PATIENCE)
        .context("the action resolves")?;
    session.reloads_and_cancels(std::iter::once(1))?;
    assert!(session.quiet(), "the action was not ended");
    release.send(())?;
    let applied = session.answer()?;
    assert_eq!(applied.id, 1.into());
    let action = applied.response_result.map_err(|error| {
        anyhow::anyhow!(
            "the quick fix the user chose was refused: {}",
            error.message
        )
    })?;
    let edits = action
        .pointer("/edit/changes")
        .and_then(|all| all.get(&uri));
    let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 5}});
    assert_eq!(
        edits,
        Some(&json!([{"range": range, "newText": "var"}])),
        "the action's own edit: {action}"
    );
    assert_eq!(session.fake.since(0, RESOLVES_ACTION)?.len(), 1, "once");

    // An action no compiler can resolve says why, never `null`.
    let unknown = json!({"title": "Use var", "data": {"uri": uri}});
    assert!(session.hand_over(2, RESOLVES_ACTION, unknown)?);
    let refused = session.answer()?;
    assert_eq!(refused.id, 2.into());
    let error = refused.response_result.err().context("a null answer")?;
    assert_eq!(error.code, -32603, "a refusal is the request's own failure");
    assert!(!error.message.is_empty(), "the refusal carries its reason");
    assert!(session.quiet(), "each answers once");
    Ok(())
}
