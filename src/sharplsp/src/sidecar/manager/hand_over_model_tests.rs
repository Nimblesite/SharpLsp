//! Every script of the proved hand-over table, played on the shipped manager.
//! `docs/models/editor-hand-over-conformance.json` is what
//! `src/proofs/EditorHandOver.lean` prints (`make _proofs-lean` diffs the
//! two), so a model that changes without the hand-over, or a hand-over without
//! the model, fails here. [SHARPLSP-ARCHITECTURE-ROUTING]
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::host_state::Host;
use crate::paths;
use crate::sidecar::fake_compiler::{Fake, Fault, Faults, answering};
use crate::tree_sitter_parse::LangId;

/// The proved table: each script is a list of acts.
const PROVED: &str = include_str!("../../../../../docs/models/editor-hand-over-conformance.json");
/// How many scripts of a request or a workspace open and four more acts there are.
const SCRIPTS: usize = 286;
/// The model's numbered paths, in the order a hand-over takes them.
const FILES: [&str; 2] = ["/model/A.cs", "/model/B.cs"];
/// How long the held request may take to start, and waits for its release.
const PATIENCE: Duration = Duration::from_secs(10);
/// The request the compiler holds, and the one whose hand-over it dies in.
const HELD: &str = "textDocument/references";
const FAILED: &str = "textDocument/hover";
/// The workspace that opens, and the requests its open and replay are made of.
const WORKSPACE: &str = "/model/Model.sln";
const OPENS: &str = "workspace/open";
const REPLAYED: &str = "textDocument/didChange";

/// One act of a script, and the state the model says it leaves.
#[derive(Deserialize, Debug)]
struct Act {
    /// `edit`, `ask`, `opens`, `answered` or `died`.
    #[serde(rename = "act")]
    name: String,
    /// The path the act is about.
    path: Option<usize>,
    /// The act's number, which is an edit's text.
    text: i32,
    /// The text the compiler holds for each path.
    compiler: Vec<i32>,
    /// The paths the compiler is owed.
    owed: Vec<usize>,
    /// Whether a request or a workspace open holds the compiler.
    busy: bool,
}

/// The compiler's side: what it holds, what it dies on, and the held request.
struct Compiler {
    /// The text it was last told for each file.
    texts: Mutex<BTreeMap<String, String>>,
    /// The file whose buffer kills it.
    fatal: Mutex<Option<String>>,
    /// Whether a workspace opened whose buffer has not arrived yet.
    opening: AtomicBool,
    /// Says the held request began, then waits for its release.
    gate: Mutex<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
}

impl Compiler {
    /// Follow the script: a workspace open is held at the buffer it replays.
    fn asked(&self, method: &str, payload: &[u8]) -> Option<Fault> {
        match method {
            OPENS => {
                self.opening.store(true, Ordering::Release);
                None
            }
            REPLAYED => {
                let died = self.told(payload);
                let replayed = self.opening.swap(false, Ordering::AcqRel);
                if replayed { self.hold() } else { died }
            }
            HELD => self.hold(),
            _ => None,
        }
    }

    /// Take a buffer, or die on it.
    fn told(&self, payload: &[u8]) -> Option<Fault> {
        let (file, text) = rmp_serde::from_slice::<(String, String)>(payload).ok()?;
        if self.fatal.lock().ok()?.as_ref() == Some(&file) {
            return Some(Fault::HangUp);
        }
        let _before = self.texts.lock().ok()?.insert(file, text);
        None
    }

    /// Hold the request until it is released.
    fn hold(&self) -> Option<Fault> {
        let gate = self.gate.lock().ok()?;
        gate.0.send(()).ok()?;
        let _released = gate.1.recv_timeout(PATIENCE);
        None
    }
}

/// The shipped manager on a compiler that follows the script.
struct Stage<'a> {
    /// Runs the manager's requests.
    runtime: &'a Arc<Runtime>,
    /// Holds the editor's buffers.
    host: Host,
    /// The manager under test.
    fake: Fake,
    /// The compiler's side.
    compiler: Arc<Compiler>,
    /// Hears the held request begin.
    begun: mpsc::Receiver<()>,
    /// Releases it.
    release: mpsc::Sender<()>,
    /// What the compiler holds: a request or a workspace open.
    asking: Option<JoinHandle<Result<Vec<u8>>>>,
}

impl<'a> Stage<'a> {
    /// The model's start: both sides hold text 0 and the compiler is idle.
    fn open(runtime: &'a Arc<Runtime>) -> Result<Self> {
        let host = Host::default();
        let (started, begun) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let compiler = Arc::new(Compiler {
            texts: Mutex::default(),
            fatal: Mutex::default(),
            opening: AtomicBool::default(),
            gate: Mutex::new((started, released)),
        });
        let side = Arc::clone(&compiler);
        let faults: Faults = Arc::new(move |method, payload| side.asked(method, payload));
        // The workspace lists the first file only.
        let answers = answering(rmp_serde::to_vec(&[(FILES[0], "Model", "Model.csproj")])?);
        let fake = Fake::connect_faulting(&host, runtime, LangId::CSharp, answers, faults);
        let stage = Self {
            runtime,
            host,
            fake,
            compiler,
            begun,
            release,
            asking: None,
        };
        for file in FILES {
            let uri = paths::path_to_lsp_uri(file)?;
            stage.host.vfs.open(uri, 0, "0".to_owned());
            stage.tell(file, "0");
        }
        Ok(stage)
    }

    /// Tell the manager a buffer changed, as the input loop does.
    fn tell(&self, file: &str, text: &str) {
        crate::semantic::notify_did_change(file, text, self.runtime, Some(&self.fake.manager));
    }

    /// Do one act the way the shipped host does it.
    fn play(&mut self, act: &Act) -> Result<()> {
        let file = act.path.and_then(|path| FILES.get(path)).copied();
        match act.name.as_str() {
            "edit" => self.edit(file.context("the edited file")?, act.text),
            "ask" => self.ask(HELD, Vec::new()),
            "opens" => self.ask(OPENS, rmp_serde::to_vec(WORKSPACE)?),
            "answered" => self.answered(),
            "died" => self.died(file.context("the fatal file")?),
            other => anyhow::bail!("an act the test does not know: {other}"),
        }
    }

    /// The editor changes a buffer.
    fn edit(&self, file: &str, text: i32) -> Result<()> {
        let uri = paths::path_to_lsp_uri(file)?;
        self.host.vfs.change(&uri, text, text.to_string());
        self.tell(file, &text.to_string());
        Ok(())
    }

    /// A request takes the compiler, which holds it.
    fn ask(&mut self, method: &'static str, payload: Vec<u8>) -> Result<()> {
        let manager = Arc::clone(&self.fake.manager);
        let asking = async move { manager.request(method, payload).await };
        self.asking = Some(self.runtime.spawn(asking));
        self.begun.recv_timeout(PATIENCE).context("it began")
    }

    /// The held request is answered.
    fn answered(&mut self) -> Result<()> {
        self.release.send(())?;
        let asking = self.asking.take().context("a request is held")?;
        let _answer = self.runtime.block_on(asking)??;
        Ok(())
    }

    /// A request whose hand-over kills the compiler at `file`.
    fn died(&self, file: &str) -> Result<()> {
        let fatal = self.compiler.fatal.lock();
        *fatal.map_err(|error| anyhow::anyhow!("{error}"))? = Some(file.to_owned());
        let asked = self.fake.manager.request(FAILED, Vec::new());
        let failed = self.runtime.block_on(asked).is_err();
        ensure!(failed, "the request fails with its hand-over");
        Ok(())
    }

    /// The state is the one the model says `act` leaves.
    fn agrees(&self, act: &Act) -> Result<()> {
        let texts = self.compiler.texts.lock();
        let texts = texts.map_err(|error| anyhow::anyhow!("{error}"))?.clone();
        let held: Vec<String> = texts.into_values().collect();
        let expected: Vec<String> = act.compiler.iter().map(ToString::to_string).collect();
        ensure!(held == expected, "the compiler holds {held:?}");
        let manager = &self.fake.manager;
        let owed = |path: &usize| manager.has_deferred_editor_update(FILES[*path]);
        let owed: Vec<usize> = (0..FILES.len()).filter(owed).collect();
        ensure!(owed == act.owed, "the compiler is owed {owed:?}");
        let busy = manager.transport.try_lock().is_err();
        ensure!(busy == act.busy, "the compiler is busy: {busy}");
        Ok(())
    }
}

/// Play one script, checking the state after every act.
fn holds_on_the_shipped_manager(runtime: &Arc<Runtime>, script: &[Act]) -> Result<()> {
    let mut stage = Stage::open(runtime)?;
    for (index, act) in script.iter().enumerate() {
        let played = stage.play(act).and_then(|()| stage.agrees(act));
        played.with_context(|| format!("act {index} of {script:#?}"))?;
    }
    // A script that ends on a held request lets it go; a death ends with none.
    if stage.asking.is_some() {
        stage.answered()?;
    }
    Ok(())
}

#[test]
fn every_script_of_the_proved_hand_over_holds_on_the_shipped_manager() -> Result<()> {
    let scripts: Vec<Vec<Act>> = serde_json::from_str(PROVED)?;
    ensure!(scripts.len() == SCRIPTS, "every script of the table");
    let runtime = Arc::new(Runtime::new()?);
    let mut plays = scripts.iter();
    plays.try_for_each(|script| holds_on_the_shipped_manager(&runtime, script))
}
