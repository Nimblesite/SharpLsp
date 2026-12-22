//! A machine without any checker: the user picks a system or verifies a file, the real
//! pinned checker is downloaded, installed and run, and the proof ends at `Proved`.
//! Tests [VERIFY-INSTALL], [VERIFY-INSTALL-TESTING], [VERIFY-GENERIC-NEUTRAL].
#![expect(
    clippy::panic_in_result_fn,
    reason = "tests assert and propagate fixture I/O errors with `?`"
)]
use super::*;
use std::ffi::{OsStr, OsString};

/// The pins the host is built with.
const LOCK: &str = include_str!("../../../build/verifiers/verifiers.lock.json");

/// Every executable a system is found by.
const TOOLS: [&str; 5] = ["lean", "lake", "leantesting", "muro", "osprey"];

/// A computer without any checker, for one user with one workspace.
struct Computer {
    /// The user's home, their data folder and the workspace.
    disk: tempfile::TempDir,
    /// The editor's connection.
    client: LspClient,
}

/// What the editor saw until a request was answered.
struct Seen {
    /// The answer.
    answer: Value,
    /// The progresses shown, by their first title.
    titles: Vec<String>,
    /// The percentages shown, in order.
    shares: Vec<u64>,
    /// The progresses that ended.
    ended: usize,
    /// The messages shown.
    messages: Vec<String>,
}

/// `PATH` without the folders that hold a checker.
fn path_without_checkers() -> anyhow::Result<OsString> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let holds = |folder: &PathBuf| {
        let suffix = std::env::consts::EXE_SUFFIX;
        let mut tools = TOOLS.iter();
        tools.any(|tool| folder.join(format!("{tool}{suffix}")).is_file())
    };
    let folders = std::env::split_paths(&path).filter(|folder| !holds(folder));
    Ok(std::env::join_paths(folders)?)
}

impl Computer {
    /// Start the editor on a new computer, its workspace trusted or not, with `config`.
    fn start(trusted: bool, config: &str) -> anyhow::Result<Self> {
        let disk = tempfile::tempdir()?;
        let shop = disk.path().join("Bücher Shop");
        std::fs::create_dir_all(&shop)?;
        for project in ["Pricing.fsproj", "Orders.csproj"] {
            let text = "<Project Sdk=\"Microsoft.NET.Sdk\" />\n";
            std::fs::write(shop.join(project), text)?;
        }
        let compilers = "[csharp]\nenabled=false\n[fsharp]\nenabled=false\n";
        std::fs::write(shop.join("sharplsp.toml"), format!("{config}{compilers}"))?;
        let client = Self::editor(disk.path(), trusted)?;
        Ok(Self { disk, client })
    }

    /// An editor window on the workspace of the computer at `disk`.
    fn editor(disk: &Path, trusted: bool) -> anyhow::Result<LspClient> {
        let shop = disk.join("Bücher Shop");
        let (path, data) = (path_without_checkers()?, disk.join("data"));
        let environment: [(&str, &OsStr); 5] = [
            ("PATH", &path),
            ("HOME", disk.as_os_str()),
            ("USERPROFILE", disk.as_os_str()),
            ("XDG_DATA_HOME", data.as_os_str()),
            ("LOCALAPPDATA", data.as_os_str()),
        ];
        let mut client = LspClient::spawn_in_with_env(Stdio::null(), Some(&shop), &environment);
        let uri = path_to_file_uri(&shop);
        let ready = client.initialize_with_params(json!({
            "processId": null, "rootUri": uri,
            "capabilities": { "window": { "workDoneProgress": true } },
            "workspaceFolders": [{ "uri": uri, "name": "Shop" }]
        }));
        assert_rpc_ok(&ready, "the host starts");
        client.notify(
            "workspace/didChangeConfiguration",
            json!({ "settings": { "workspaceTrusted": trusted } }),
        );
        Ok(client)
    }

    /// The workspace.
    fn shop(&self) -> PathBuf {
        self.disk.path().join("Bücher Shop")
    }

    /// Run a verify command as an editor does: accept progress, and note what is shown.
    fn command(&mut self, name: &str, arguments: &Value) -> Seen {
        let id = self.client.next_id();
        let command = format!("sharplsp.lspVerify.{name}");
        self.client.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "workspace/executeCommand",
            "params": { "command": command, "arguments": [arguments] }
        }));
        let mut seen = Seen {
            answer: Value::Null,
            titles: Vec::new(),
            shares: Vec::new(),
            ended: 0,
            messages: Vec::new(),
        };
        loop {
            let message = self.client.recv();
            match message["method"].as_str() {
                None if message["id"] == json!(id) => {
                    seen.answer = message;
                    return seen;
                }
                Some("window/workDoneProgress/create") => self
                    .client
                    .send(&json!({ "jsonrpc": "2.0", "id": message["id"], "result": null })),
                Some("window/showMessage") => seen
                    .messages
                    .extend(message["params"]["message"].as_str().map(str::to_owned)),
                Some("$/progress") => seen.progress(&message["params"]["value"]),
                _ => {}
            }
        }
    }

    /// Add `system` to `project` and verify the new proof, as the wizard does.
    fn choose(&mut self, system: &str, project: &str) -> anyhow::Result<Seen> {
        let added = self.client.request(
            "sharplsp/verify/add",
            json!({ "workspaceRoot": self.shop(), "projectPath": self.shop().join(project), "verifier": system }),
        );
        let file = &added["result"]["verifyFile"];
        anyhow::ensure!(file.is_string(), "{system} was not added: {added}");
        Ok(self.command("verifyFile", &json!({ "file_path": file })))
    }

    /// What the wizard is told about `system`.
    fn offer(&mut self, system: &str) -> Value {
        let seen = self.command("capabilities", &json!({}));
        assert!(seen.titles.is_empty(), "looking installs nothing");
        let systems = seen.answer["result"]["verifiers"].as_array();
        let mut systems = systems.into_iter().flatten();
        let offered = systems.find(|offered| offered["id"] == system);
        offered.cloned().unwrap_or_default()
    }

    /// Everything outside the workspace that exists now, unfinished work included.
    fn installed(&self) -> Vec<String> {
        let root = self.disk.path().join("data");
        let mut found = Vec::new();
        let mut folders = vec![(root, 0)];
        while let Some((folder, depth)) = folders.pop() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                found.push(entry.file_name().to_string_lossy().into_owned());
                if depth < 3 && entry.path().is_dir() {
                    folders.push((entry.path(), depth + 1));
                }
            }
        }
        found
    }
}

impl Seen {
    /// Note one `$/progress` value.
    fn progress(&mut self, value: &Value) {
        match value["kind"].as_str() {
            Some("begin") => {
                assert_eq!(value["cancellable"], true, "{value}");
                let title = value["title"].as_str().unwrap_or_default();
                self.titles.push(title.to_owned());
            }
            Some("report") => self.shares.extend(value["percentage"].as_u64()),
            _ => self.ended += 1,
        }
    }

    /// The verdict, or the whole answer when there is none.
    fn verdict(&self) -> &Value {
        let verdict = self.answer.pointer("/result/verdict/kind");
        verdict.unwrap_or(&self.answer)
    }
}

/// The pin of `system`.
fn pin(system: &str) -> anyhow::Result<Value> {
    let lock: Value = serde_json::from_str(LOCK)?;
    Ok(lock[system].clone())
}

/// Whether `system`'s own tool has a build for this computer.
fn has_build(system: &str) -> anyhow::Result<bool> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        os => os,
    };
    let chip = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let pin = pin(system)?;
    let build = &pin["platforms"][format!("{os}-{chip}")];
    Ok(pin.get("platforms").is_none() || build.is_object())
}

/// `system` with its version, as the user reads it.
fn versioned(system: &str) -> anyhow::Result<String> {
    let pin = pin(system)?;
    let part = |name: &str| pin[name].as_str().unwrap_or_default().to_owned();
    Ok(format!("{} {}", part("name"), part("version")))
}

/// Choose `system` on a computer without it, whose tools `needs` are all missing: each is
/// installed once with progress, the new proof is proved, and later checks install nothing.
fn from_nothing_to_proved(system: &str, needs: &[&str]) -> anyhow::Result<()> {
    let mut computer = Computer::start(true, "")?;
    let offered = computer.offer(system);
    assert_eq!(offered["available"], false, "{offered}");
    if !needs
        .iter()
        .try_fold(true, |all, id| has_build(id).map(|has| all && has))?
    {
        return says_there_is_no_build(&mut computer, system, &offered);
    }
    assert_eq!(offered["install"], "automatic", "{offered}");
    let seen = computer.choose(system, "Pricing.fsproj")?;
    assert_eq!(seen.verdict(), "Proved", "{:?}", seen.messages);
    let expected = needs
        .iter()
        .map(|id| Ok(format!("Installing {}", versioned(id)?)));
    let expected = expected.collect::<anyhow::Result<Vec<_>>>()?;
    assert_eq!(seen.titles, expected, "each missing tool, once");
    assert_eq!(seen.ended, needs.len(), "every progress ends");
    assert!(seen.shares.len() > needs.len(), "{:?}", seen.shares);
    assert!(seen.shares.iter().all(|share| *share <= 100));
    assert_eq!(
        seen.messages,
        Vec::<String>::new(),
        "nothing to complain about"
    );
    assert!(!computer.installed().contains(&".unfinished".to_owned()));

    let offered = computer.offer(system);
    assert_eq!(offered["available"], true, "{offered}");
    assert_eq!(offered.get("install"), None, "{offered}");
    let again = computer.choose(system, "Orders.csproj")?;
    assert_eq!(again.verdict(), "Proved");
    assert!(
        again.titles.is_empty(),
        "installed once: {:?}",
        again.titles
    );

    // A new window on the same computer finds the tool.
    computer.client.shutdown_and_exit();
    computer.client = Computer::editor(computer.disk.path(), true)?;
    let all = computer.command("verifyWorkspace", &json!({}));
    assert!(all.titles.is_empty() && all.messages.is_empty());
    let files = all.answer["result"]["files"].as_array().map_or(0, Vec::len);
    assert!(files >= 2, "{}", all.answer);
    computer.client.shutdown_and_exit();
    Ok(())
}

/// Where a tool has no build, the user hears so before and after choosing, and nothing is
/// downloaded.
fn says_there_is_no_build(
    computer: &mut Computer,
    system: &str,
    offered: &Value,
) -> anyhow::Result<()> {
    let hint = offered["install_hint"].as_str().unwrap_or_default();
    assert_eq!(offered["install"], "unsupported", "{offered}");
    assert!(hint.contains("has no build for"), "{hint}");
    let seen = computer.choose(system, "Pricing.fsproj")?;
    let said = seen.answer["error"]["message"].as_str().unwrap_or_default();
    assert_eq!(said, format!("{hint}."));
    assert!(seen.titles.is_empty() && computer.installed().is_empty());
    Ok(())
}

#[test]
fn muro_is_installed_when_it_is_first_needed() -> anyhow::Result<()> {
    from_nothing_to_proved("muro", &["muro"])
}

#[test]
fn osprey_is_installed_when_it_is_first_needed() -> anyhow::Result<()> {
    from_nothing_to_proved("osprey", &["osprey"])
}

#[test]
fn lean_is_installed_when_it_is_first_needed() -> anyhow::Result<()> {
    from_nothing_to_proved("lean", &["lean"])
}

#[test]
fn leantesting_brings_the_lean_it_runs() -> anyhow::Result<()> {
    require_dotnet();
    from_nothing_to_proved("leantesting", &["lean", "leantesting"])
}
