//! A result never outlives what it rests on, for a system the host has never heard of.
//! Tests [VERIFY-INVARIANTS-SOUNDNESS], [VERIFY-GENERIC-OPEN], [VERIFY-ARCHITECTURE-LSP].

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;
use lspkit_server::verify::adapters::current_file_report;
use lspkit_server::verify::wire::{
    CodeBridgeLink, Freshness, SourceRange, TargetLanguage, Verdict, VerificationObligation,
    VerifierCapabilities, VerifierInfo, VerifyFileParams,
};
use lspkit_server::verify::{VerifierBackend, VerifyContext, VerifyError};
use serde_json::{Value, json};

use super::*;
use crate::config_verify::VerifyConfig;
use crate::signal::Signal;

/// How long a test waits for a check.
const WAIT: Duration = Duration::from_secs(20);

/// A proof system from the future: `*.zeno`, one theorem per file, whose first line names
/// the code it is about.
#[derive(Debug, Default)]
struct Zeno {
    /// Every check it was asked for, by file name.
    checks: Signal<Vec<String>>,
    /// Checks that never finish, until it is cleared.
    stuck: Signal<bool>,
    /// Checks running now, and the most that ever ran at once.
    running: Signal<(usize, usize)>,
}

/// One running check, over when it is dropped: finished or killed.
struct Running<'a>(&'a Zeno);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.running.update(|(now, _)| *now -= 1);
    }
}

#[async_trait]
impl VerifierBackend for Zeno {
    fn id(&self) -> &'static str {
        "zeno"
    }

    async fn info(&self, _: &VerifyContext) -> VerifierInfo {
        VerifierInfo {
            id: "zeno".to_owned(),
            display_name: "Zeno".to_owned(),
            summary: String::new(),
            extensions: vec![".zeno".to_owned()],
            manifest_files: Vec::new(),
            capabilities: VerifierCapabilities {
                batch_check: true,
                counterexamples: false,
                code_generation: false,
                code_bridge: true,
                axiom_audit: false,
            },
            available: true,
            version: None,
            install_hint: String::new(),
            homepage: String::new(),
            enabled: true,
        }
    }

    fn handles_file(&self, file: &Path) -> bool {
        paths::has_extension(file, &["zeno"])
    }

    async fn verify_file(
        &self,
        _: &VerifyContext,
        params: &VerifyFileParams,
    ) -> Result<VerificationFileReport, VerifyError> {
        let file = PathBuf::from(&params.file_path);
        let name = paths::file_name_of(&file).unwrap_or_default();
        self.checks.update(|checks| checks.push(name.to_owned()));
        self.running.update(|(now, most)| {
            *now += 1;
            *most = (*most).max(*now);
        });
        let _running = Running(self);
        self.stuck.until(|| !self.stuck.get()).await;
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let source = text.lines().next().unwrap_or_default().to_owned();
        let row = theorem(&params.file_path, &source);
        Ok(current_file_report(
            &params.file_path,
            "zeno",
            Verdict::Proved,
            1,
            vec![row],
            Vec::new(),
        ))
    }
}

/// The theorem in `file` about `source`.
fn theorem(file: &str, source: &str) -> VerificationObligation {
    let range = SourceRange {
        start_line: 0,
        start_col: 0,
        end_line: 1,
        end_col: 0,
    };
    let bridge = (!source.is_empty()).then(|| CodeBridgeLink {
        source_file: source.to_owned(),
        source_range: range.clone(),
        symbol_name: "Ledger.scale".to_owned(),
        source_language: TargetLanguage::FSharp,
        proof_file: file.to_owned(),
        proof_range: range.clone(),
        theorem_name: "t".to_owned(),
        drifted: false,
        drift_reason: None,
        revision_matches: true,
    });
    VerificationObligation {
        id: format!("zeno:{file}"),
        name: "t".to_owned(),
        verifier_id: "zeno".to_owned(),
        kind: lspkit_server::verify::wire::ObligationKind::Theorem,
        verdict: Verdict::Proved,
        freshness: Freshness::Current,
        file_path: file.to_owned(),
        range,
        detail: Some("Never grows.".to_owned()),
        reason: None,
        doc: None,
        axioms: Vec::new(),
        duration_ms: None,
        fuel_used: None,
        has_hole: false,
        parties: Vec::new(),
        bridge,
    }
}

/// A host over a real folder of F#, C# and proofs.
struct Bench {
    /// Keeps the folder.
    _folder: tempfile::TempDir,
    /// The folder's real path.
    root: PathBuf,
    /// Runs the checks.
    runtime: tokio::runtime::Runtime,
    /// The host root.
    state: Host,
    /// What the editor is told.
    sent: crossbeam_channel::Receiver<Message>,
    /// The way there.
    sender: crossbeam_channel::Sender<Message>,
    /// The system.
    zeno: Arc<Zeno>,
    /// The mount under test.
    host: VerifyHost,
}

/// The sources and the proof about each; `Free.zeno` is about no code.
const PROOFS: [(&str, &str); 3] = [
    ("Größe.zeno", "Größe.fs"),
    ("Ledger.zeno", "Ledger.cs"),
    ("Free.zeno", ""),
];

impl Bench {
    /// Every proof checked and current, opened as `opened` spells the folder.
    fn new(config: &VerifyConfig, link: bool) -> anyhow::Result<Self> {
        let folder = tempfile::tempdir()?;
        let real = paths::canonical_buf(folder.path())
            .context("real path")?
            .join("Real");
        std::fs::create_dir(&real)?;
        let opened = if link { linked(&real)? } else { real.clone() };
        for (proof, source) in PROOFS {
            let about = if source.is_empty() {
                PathBuf::new()
            } else {
                real.join(source)
            };
            if !source.is_empty() {
                std::fs::write(&about, "one\ntwo\n")?;
            }
            std::fs::write(real.join(proof), format!("{}\n", about.display()))?;
        }
        let state = Host::default();
        state.set_workspace_trusted(true);
        let (sender, sent) = crossbeam_channel::unbounded();
        let host = VerifyHost::mount(&state, &opened, config, &sender);
        let zeno = Arc::new(Zeno::default());
        host.service.register_backend(Arc::<Zeno>::clone(&zeno));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let bench = Self {
            _folder: folder,
            root: opened,
            runtime,
            state,
            sent,
            sender,
            zeno,
            host,
        };
        for (proof, _) in PROOFS {
            let params = super::super::rechecks::on_disk(&real.join(proof));
            let _report = bench
                .runtime
                .block_on(bench.host.service.verify_file(&params))?;
        }
        let _checks = bench.zeno.checks.set(Vec::new());
        let _setup: Vec<_> = bench.sent.try_iter().collect();
        Ok(bench)
    }

    /// The editor sends `method` about `file`.
    fn tell(&mut self, method: &str, file: &str) -> anyhow::Result<()> {
        let uri = paths::native_path_to_uri(&self.root.join(file))?;
        let params = json!({ "textDocument": { "uri": uri } });
        let notice = Notification::new(format!("textDocument/{method}"), params);
        self.host.observe(&notice, &self.runtime, &self.sender);
        Ok(())
    }

    /// The disk changed: `file` was created (1), changed (2) or deleted (3).
    fn touch(&mut self, method: &str, changes: &[(&str, i32)]) -> anyhow::Result<()> {
        let changes: Vec<Value> = changes
            .iter()
            .map(|(file, typ)| {
                let uri = paths::native_path_to_uri(&self.root.join(file))?;
                Ok(json!({ "uri": uri, "type": typ }))
            })
            .collect::<anyhow::Result<_>>()?;
        let notice = Notification::new(method.to_owned(), json!({ "changes": changes }));
        self.host.observe(&notice, &self.runtime, &self.sender);
        Ok(())
    }

    /// Open `file` in the editor with `text`.
    fn open(&self, file: &str, text: &str) -> anyhow::Result<()> {
        let uri = paths::native_path_to_uri(&self.root.join(file))?;
        self.state.vfs.open(uri.parse()?, 1, text.to_owned());
        Ok(())
    }

    /// The proofs whose shown result is not current.
    fn retired(&self) -> Vec<String> {
        self.shown(|freshness| *freshness != Freshness::Current)
    }

    /// The proofs whose shown freshness is `wanted`, in name order.
    fn shown(&self, wanted: impl Fn(&Freshness) -> bool) -> Vec<String> {
        let report = self.host.service.workspace_report();
        let files = report.files.iter().filter(|file| wanted(&file.freshness));
        files
            .filter_map(|file| paths::file_name_of(Path::new(&file.file_path)).map(str::to_owned))
            .collect()
    }

    /// Wait until every shown result is current again; returns what was checked.
    fn settled(&self) -> anyhow::Result<Vec<String>> {
        self.wait(|| self.retired().is_empty())?;
        let mut checks = self.zeno.checks.set(Vec::new());
        checks.sort();
        Ok(checks)
    }

    /// Wait until `done`.
    fn wait(&self, done: impl Fn() -> bool) -> anyhow::Result<()> {
        let poll = async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        self.runtime
            .block_on(async { tokio::time::timeout(WAIT, poll).await })
            .with_context(|| format!("still waiting: {:?}", self.retired()))
    }
}

/// `real`, reached through a symbolic link.
#[cfg(unix)]
fn linked(real: &Path) -> anyhow::Result<PathBuf> {
    let link = real.with_file_name("Linked");
    std::os::unix::fs::symlink(real, &link)?;
    Ok(link)
}

/// Windows needs a privilege to make links.
#[cfg(not(unix))]
fn linked(real: &Path) -> anyhow::Result<PathBuf> {
    Ok(real.to_path_buf())
}

#[test]
fn an_edit_retires_exactly_the_proofs_about_it_and_a_save_checks_them_again() -> anyhow::Result<()>
{
    for link in [false, true] {
        let mut bench = Bench::new(&VerifyConfig::default(), link)?;
        for (proof, source) in PROOFS {
            for edited in [source, proof].into_iter().filter(|file| !file.is_empty()) {
                bench.tell("didChange", edited)?;
                bench.tell("didChange", edited)?;
                anyhow::ensure!(
                    bench.retired() == [proof],
                    "{edited}: {:?}",
                    bench.retired()
                );
                anyhow::ensure!(bench.zeno.checks.get().is_empty(), "typing runs nothing");
                bench.tell("didSave", edited)?;
                anyhow::ensure!(bench.settled()? == [proof], "{edited}");
            }
        }
        bench.tell("didChange", "Unrelated.fs")?;
        bench.tell("didSave", "Unrelated.cs")?;
        anyhow::ensure!(bench.retired().is_empty() && bench.settled()?.is_empty());
    }
    Ok(())
}

#[test]
fn checking_on_save_can_be_turned_off_and_retiring_cannot() -> anyhow::Result<()> {
    let config = VerifyConfig {
        verify_on_save: false,
        ..VerifyConfig::default()
    };
    let mut bench = Bench::new(&config, false)?;
    bench.tell("didChange", "Ledger.cs")?;
    bench.tell("didSave", "Ledger.cs")?;
    bench.touch(PROOF_FILES_CHANGED, &[("Free.zeno", 2)])?;
    anyhow::ensure!(
        bench.retired() == ["Free.zeno", "Ledger.zeno"],
        "{:?}",
        bench.retired()
    );
    anyhow::ensure!(bench.zeno.checks.get().is_empty());
    bench.host.configure(&VerifyConfig::default(), true);
    bench.tell("didSave", "Ledger.cs")?;
    bench.tell("didSave", "Free.zeno")?;
    anyhow::ensure!(bench.settled()? == ["Free.zeno", "Ledger.zeno"]);
    Ok(())
}

#[test]
fn a_result_says_nothing_about_text_the_disk_does_not_hold() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), false)?;
    bench.open("Ledger.cs", "one\ntwo\n")?;
    retire_unsaved(&bench.host.service, &bench.state, None);
    anyhow::ensure!(bench.retired().is_empty(), "the buffer is what was checked");

    bench.open("Ledger.cs", "one\nunsaved\n")?;
    bench.tell("didSave", "Ledger.zeno")?;
    bench.wait(|| !bench.zeno.checks.get().is_empty() && bench.retired() == ["Ledger.zeno"])?;

    bench.open("Free.zeno", "\nunsaved\n")?;
    let checked = PathBuf::from(
        &bench
            .host
            .service
            .workspace_report()
            .files
            .first()
            .context("a report")?
            .file_path,
    );
    anyhow::ensure!(checked.ends_with("Free.zeno"), "{checked:?}");
    retire_unsaved(&bench.host.service, &bench.state, Some(&checked));
    anyhow::ensure!(
        bench.retired() == ["Ledger.zeno"],
        "its buffer is what was checked"
    );
    retire_unsaved(&bench.host.service, &bench.state, None);
    anyhow::ensure!(bench.retired() == ["Free.zeno", "Ledger.zeno"]);
    Ok(())
}

#[test]
fn closing_keeps_results_unless_it_throws_edits_away() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), false)?;
    bench.open("Größe.fs", "one\ntwo\n")?;
    bench.tell("didClose", "Größe.fs")?;
    bench.tell("didClose", "Free.zeno")?;
    anyhow::ensure!(bench.retired().is_empty() && bench.sent.try_iter().next().is_none());

    bench.open("Größe.fs", "one\nunsaved\n")?;
    bench.tell("didClose", "Größe.fs")?;
    anyhow::ensure!(bench.retired() == ["Größe.zeno"], "{:?}", bench.retired());
    Ok(())
}

#[test]
fn changes_outside_the_editor_count_and_an_open_file_answers_for_itself() -> anyhow::Result<()> {
    for method in ["workspace/didChangeWatchedFiles", PROOF_FILES_CHANGED] {
        let mut bench = Bench::new(&VerifyConfig::default(), true)?;
        bench.touch(
            method,
            &[("Größe.fs", 2), ("Ledger.cs", 1), ("Größe.fs", 2)],
        )?;
        anyhow::ensure!(
            bench.settled()? == ["Größe.zeno", "Ledger.zeno"],
            "{method}"
        );

        bench.open("Ledger.cs", "one\ntwo\n")?;
        bench.touch(method, &[("Ledger.cs", 2), ("Unrelated.fs", 2)])?;
        anyhow::ensure!(bench.retired().is_empty() && bench.settled()?.is_empty());

        std::fs::remove_file(bench.root.join("Free.zeno"))?;
        bench.touch(method, &[("Free.zeno", 3), ("Free.zeno", 3)])?;
        let left = bench.shown(|_| true);
        anyhow::ensure!(left == ["Größe.zeno", "Ledger.zeno"], "{left:?}");
        let cleared = bench.sent.try_iter().filter(clears).count();
        anyhow::ensure!(cleared == 1, "cleared {cleared} times");

        for malformed in [
            Value::Null,
            json!({}),
            json!({ "changes": 7 }),
            json!({ "changes": [{ "uri": "untitled:x", "type": 2 }] }),
        ] {
            let notice = Notification::new(method.to_owned(), malformed);
            bench.host.observe(&notice, &bench.runtime, &bench.sender);
        }
        anyhow::ensure!(bench.retired().is_empty() && bench.sent.try_iter().next().is_none());
    }
    Ok(())
}

/// Whether `message` clears a file's problems.
fn clears(message: &Message) -> bool {
    matches!(message, Message::Notification(notice)
        if notice.method == "textDocument/publishDiagnostics" && notice.params["diagnostics"] == json!([]))
}

#[test]
fn the_watcher_reports_what_shown_proofs_rest_on_and_nothing_else() -> anyhow::Result<()> {
    let bench = Bench::new(&VerifyConfig::default(), false)?;
    let seen = |file: &str, typ| {
        let changes = proof_changes(&bench.state, &bench.root.join(file), typ);
        let named = changes.into_iter().map(|(path, typ)| {
            (
                paths::file_name_of(&path).unwrap_or_default().to_owned(),
                typ,
            )
        });
        named.collect::<Vec<_>>()
    };
    std::fs::write(bench.root.join("notes.txt"), "")?;
    anyhow::ensure!(seen("notes.txt", 2).is_empty() && seen("gone.txt", 3).is_empty());
    anyhow::ensure!(seen("Free.zeno", 2) == [("Free.zeno".to_owned(), 2)]);
    anyhow::ensure!(seen("Ledger.cs", 1) == [("Ledger.cs".to_owned(), 1)]);
    std::fs::remove_file(bench.root.join("Ledger.cs"))?;
    anyhow::ensure!(
        seen("Ledger.cs", 2) == [("Ledger.cs".to_owned(), 3)],
        "a rename away is a change"
    );
    std::fs::remove_dir_all(&bench.root)?;
    let all = proof_changes(&bench.state, &bench.root, 2);
    anyhow::ensure!(
        all.len() == PROOFS.len(),
        "a folder takes its proofs with it: {all:?}"
    );
    anyhow::ensure!(
        proof_changes(&Host::default(), &bench.root, 3).is_empty(),
        "nothing shown"
    );
    Ok(())
}

/// `VerifierVerdicts.start_exclusive` and `start_loses_nothing`, on the shipped scheduler.
#[test]
fn fast_saves_replace_the_check_they_outdate_and_lose_no_file() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), false)?;
    let _ = bench.zeno.stuck.set(true);
    let _ = bench.zeno.running.set((0, 0));
    for save in 1..=10 {
        bench.tell("didSave", "Ledger.zeno")?;
        bench
            .wait(|| bench.zeno.checks.read(Vec::len) >= save && bench.zeno.running.get().0 == 1)?;
    }
    anyhow::ensure!(
        bench.zeno.running.get().1 <= 2,
        "the outdated check is killed: {:?}",
        bench.zeno.running.get()
    );

    // One change outdates it again and brings two more files along.
    bench.touch(
        PROOF_FILES_CHANGED,
        &[("Größe.fs", 2), ("Ledger.cs", 2), ("Free.zeno", 2)],
    )?;
    bench.wait(|| bench.zeno.running.get().0 == 1)?;
    let _checks = bench.zeno.checks.set(Vec::new());
    bench.tell("didSave", "Größe.zeno")?;
    let _ = bench.zeno.stuck.set(false);
    bench.wait(|| bench.retired().is_empty() && bench.zeno.running.get().0 == 0)?;
    let all = ["Free.zeno", "Größe.zeno", "Ledger.zeno"];
    anyhow::ensure!(bench.shown(|freshness| *freshness == Freshness::Current) == all);
    Ok(())
}

#[test]
fn an_editor_that_opened_a_link_is_told_about_the_files_it_knows() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), true)?;
    bench.tell("didChange", "Größe.fs")?;
    let told = bench.sent.try_iter().find_map(|message| match message {
        Message::Notification(notice) if notice.method.ends_with("stateChanged") => {
            Some(notice.params)
        }
        _ => None,
    });
    let told = told.context("the edit is announced")?;
    let files = told["files"].as_array().context("files")?;
    anyhow::ensure!(files.len() == PROOFS.len(), "{told}");
    let folder = bench.root.to_string_lossy();
    for file in files {
        let row = &file["obligations"][0];
        let mut named = vec![&file["file_path"], &row["file_path"]];
        named.extend(row["bridge"].get("source_file"));
        named.extend(row["bridge"].get("proof_file"));
        for path in named {
            let path = path.as_str().context("a path")?;
            anyhow::ensure!(path.starts_with(&*folder), "{path} is not under {folder}");
            anyhow::ensure!(Path::new(path).is_file(), "{path}");
        }
    }
    Ok(())
}
