//! The workbench of the installer's tests: one computer without the checker.

use std::collections::BTreeSet;

use super::super::*;
use crate::verifiers::install::tests::server::{Answer, Server};
use crate::verifiers::install::tests::targz;

/// The executable the pins name: on nobody's `PATH`.
const PROGRAM: &str = "sharplsp-test-muro";

/// One computer without the checker, its workspace and the editor's end of the connection.
pub(super) struct Bench {
    /// The workspace and the tools folder.
    pub(super) disk: tempfile::TempDir,
    /// Where the checker comes from.
    pub(super) server: Server,
    /// The host root.
    pub(super) state: Host,
    /// The mounted engine.
    pub(super) host: VerifyHost,
    /// Runs the engine.
    pub(super) runtime: tokio::runtime::Runtime,
    /// To the editor.
    pub(super) sender: crossbeam_channel::Sender<Message>,
    /// What the editor receives.
    pub(super) receiver: crossbeam_channel::Receiver<Message>,
    /// Requests sent so far.
    sent: i32,
}

/// What the editor saw until its last request was answered.
#[derive(Default)]
pub(super) struct Seen {
    /// The answers, in the order they came.
    pub(super) answers: Vec<Response>,
    /// The titles of the progresses.
    pub(super) titles: Vec<String>,
    /// How many progresses ended.
    pub(super) ended: usize,
    /// The messages shown.
    pub(super) messages: Vec<String>,
}

impl Seen {
    /// The verdict of the only answer, or its error.
    pub(super) fn verdict(&self) -> String {
        let [answer] = self.answers.as_slice() else {
            return format!("{} answers", self.answers.len());
        };
        match &answer.response_result {
            Ok(result) => {
                let verdict = result.pointer("/verdict/kind").and_then(Value::as_str);
                verdict.unwrap_or("no verdict").to_owned()
            }
            Err(error) => format!("{}: {}", error.code, error.message),
        }
    }

    /// Add what `notice` shows.
    pub(super) fn note(&mut self, notice: &Notification) {
        let text = |place: &str| {
            let text = notice.params.pointer(place).and_then(Value::as_str);
            text.map(str::to_owned)
        };
        if notice.method == "window/showMessage" {
            self.messages.extend(text("/message"));
        } else if notice.method == "$/progress" {
            self.titles.extend(text("/value/title"));
            self.ended += usize::from(text("/value/kind").as_deref() == Some("end"));
        }
    }

    /// The result of the only answer.
    pub(super) fn result(&self) -> Value {
        let answer = self.answers.first();
        answer
            .and_then(|answer| answer.response_result.clone().ok())
            .unwrap_or_default()
    }
}

impl Bench {
    /// A trusted workspace with three books, and a server answering as `script` says.
    pub(super) fn new(script: &[Answer]) -> anyhow::Result<Self> {
        Self::with(script, "linux-x64", |_| {})
    }

    /// The same on `platform`, with the pins as `change` leaves them.
    pub(super) fn with(
        script: &[Answer],
        platform: &str,
        change: impl FnOnce(&mut Value),
    ) -> anyhow::Result<Self> {
        let disk = tempfile::tempdir()?;
        let shop = disk.path().join("Bücher Shop");
        std::fs::create_dir(&shop)?;
        for book in ["A.muro", "B.muro", "C.muro"] {
            std::fs::write(shop.join(book), "book\n")?;
        }
        let checker = std::fs::read_to_string(proving_muro(disk.path())?)?;
        let server = Server::start(&targz(&format!("muro-1/{PROGRAM}"), &checker)?, script)?;
        let pin = server.pin();
        let mut lock = json!({ "muro": {
            "name": "Muro", "version": "1.0", "kind": "tar.gz", "executable": PROGRAM,
            "platforms": { "linux-x64": { "url": pin.url, "sha256": pin.sha256 } },
        }});
        change(&mut lock);
        let state = trusted_host();
        let (sender, receiver) = crossbeam_channel::unbounded();
        let tools = disk.path().join("data").join("tools");
        let installer = Installer::of((&state, &sender), &lock, platform, tools)?;
        let config = config_verify::VerifyConfig::default();
        let host = VerifyHost::mount_with(installer, &state, &shop, &config, &sender);
        Ok(Self {
            disk,
            server,
            state,
            host,
            runtime: runtime()?,
            sender,
            receiver,
            sent: 0,
        })
    }

    /// The book `name`.
    pub(super) fn book(&self, name: &str) -> PathBuf {
        self.disk.path().join("Bücher Shop").join(name)
    }

    /// Send `sharplsp.lspVerify.<action>`.
    pub(super) fn send(&mut self, action: &str, arguments: &Value) {
        self.sent += 1;
        let name = format!("sharplsp.lspVerify.{action}");
        let request = command(self.sent, &name, &json!([arguments]));
        let taken = self.host.dispatch(&request, &self.runtime, &self.sender);
        assert!(taken, "{action} is a verify command");
    }

    /// Accept every progress, and note what is shown, until `done`.
    pub(super) fn watch(&self, done: impl Fn(&Seen) -> bool) -> anyhow::Result<Seen> {
        let mut seen = Seen::default();
        while !done(&seen) {
            match self.receiver.recv_timeout(WAIT)? {
                Message::Response(answer) => seen.answers.push(answer),
                Message::Request(asked) if asked.method == "window/workDoneProgress/create" => {
                    let accepted = Response::new_ok(asked.id, Value::Null);
                    anyhow::ensure!(crate::client_requests::deliver(&self.state, &accepted));
                }
                Message::Request(_) => {}
                Message::Notification(notice) => seen.note(&notice),
            }
        }
        Ok(seen)
    }

    /// Run one command to its answer.
    pub(super) fn run(&mut self, action: &str, arguments: &Value) -> anyhow::Result<Seen> {
        self.send(action, arguments);
        self.watch(|seen| !seen.answers.is_empty())
    }

    /// Verify the book `name`.
    pub(super) fn verify(&mut self, name: &str) -> anyhow::Result<Seen> {
        let file = self.book(name);
        self.run("verifyFile", &json!({ "file_path": file }))
    }

    /// Save the book `name`, and what is shown until its check is over.
    pub(super) fn save(&mut self, name: &str) -> anyhow::Result<Seen> {
        let saved = document("textDocument/didSave", &self.book(name))?;
        self.host.observe(&saved, &self.runtime, &self.sender);
        std::thread::sleep(Duration::from_millis(400));
        self.run("detectTools", &json!({}))
    }

    /// The settings change to `change`d ones, in a workspace that is `trusted` or not.
    pub(super) fn settings(
        &mut self,
        trusted: bool,
        change: impl FnOnce(&mut config_verify::VerifyConfig),
    ) {
        let mut config = config_verify::VerifyConfig::default();
        change(&mut config);
        self.host.configure(&config, trusted);
    }

    /// What the wizard is told about the system: its offer and how to get it.
    pub(super) fn offer(&mut self) -> anyhow::Result<(bool, Value, String)> {
        let result = self.run("capabilities", &json!({}))?.result();
        let systems = result["verifiers"].as_array().cloned().unwrap_or_default();
        let muro = systems.into_iter().find(|system| system["id"] == "muro");
        let muro = muro.context("Muro is offered")?;
        let hint = muro["install_hint"].as_str().unwrap_or_default().to_owned();
        let install = muro.get("install").cloned().unwrap_or_default();
        Ok((muro["available"] == true, install, hint))
    }

    /// How often the server was asked.
    pub(super) fn downloads(&self) -> usize {
        self.server.asked.read(Vec::len)
    }

    /// The files and folders the installer keeps for the system.
    pub(super) fn kept(&self) -> BTreeSet<String> {
        let folder = self.disk.path().join("data").join("tools").join("muro");
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let names = entries.map(|entry| entry.file_name().to_string_lossy().into_owned());
        names.filter(|name| name != ".lock").collect()
    }
}
