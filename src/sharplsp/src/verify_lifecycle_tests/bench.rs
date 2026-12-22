//! The workbench of the lifecycle tests: an open workspace whose proofs belong to a system
//! the host has never heard of.

use std::sync::Arc;
use std::time::Duration;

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
pub(super) const WAIT: Duration = Duration::from_secs(20);

/// A proof system from the future: `*.zeno`, one theorem per file, whose first line names
/// the code it is about.
#[derive(Debug, Default)]
pub(super) struct Zeno {
    /// Every check it was asked for, by file name.
    pub(super) checks: Signal<Vec<String>>,
    /// Checks that never finish, until it is cleared.
    pub(super) stuck: Signal<bool>,
    /// Checks running now, and the most that ever ran at once.
    pub(super) running: Signal<(usize, usize)>,
}

/// One running check, over when it is dropped: finished or killed.
pub(super) struct Running<'a>(&'a Zeno);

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
pub(super) fn theorem(file: &str, source: &str) -> VerificationObligation {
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
pub(super) struct Bench {
    /// Keeps the folder.
    pub(super) _folder: tempfile::TempDir,
    /// The folder's real path.
    pub(super) root: PathBuf,
    /// Runs the checks.
    pub(super) runtime: tokio::runtime::Runtime,
    /// The host root.
    pub(super) state: Host,
    /// What the editor is told.
    pub(super) sent: crossbeam_channel::Receiver<Message>,
    /// The way there.
    pub(super) sender: crossbeam_channel::Sender<Message>,
    /// The system.
    pub(super) zeno: Arc<Zeno>,
    /// The mount under test.
    pub(super) host: VerifyHost,
}

/// The sources and the proof about each; `Free.zeno` is about no code.
pub(super) const PROOFS: [(&str, &str); 3] = [
    ("Größe.zeno", "Größe.fs"),
    ("Ledger.zeno", "Ledger.cs"),
    ("Free.zeno", ""),
];

impl Bench {
    /// Every proof checked and current, opened as `opened` spells the folder.
    pub(super) fn new(config: &VerifyConfig, link: bool) -> anyhow::Result<Self> {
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
            let params = crate::verify_host::rechecks::on_disk(&real.join(proof));
            let _report = bench
                .runtime
                .block_on(bench.host.service.verify_file(&params))?;
        }
        let _checks = bench.zeno.checks.set(Vec::new());
        let _setup: Vec<_> = bench.sent.try_iter().collect();
        Ok(bench)
    }

    /// The editor sends `method` about `file`.
    pub(super) fn tell(&mut self, method: &str, file: &str) -> anyhow::Result<()> {
        let uri = paths::native_path_to_uri(&self.root.join(file))?;
        let params = json!({ "textDocument": { "uri": uri } });
        let notice = Notification::new(format!("textDocument/{method}"), params);
        self.host.observe(&notice, &self.runtime, &self.sender);
        Ok(())
    }

    /// The disk changed: `file` was created (1), changed (2) or deleted (3).
    pub(super) fn touch(&mut self, method: &str, changes: &[(&str, i32)]) -> anyhow::Result<()> {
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
    pub(super) fn open(&self, file: &str, text: &str) -> anyhow::Result<()> {
        let uri = paths::native_path_to_uri(&self.root.join(file))?;
        self.state.vfs.open(uri.parse()?, 1, text.to_owned());
        Ok(())
    }

    /// The proofs whose shown result is not current.
    pub(super) fn retired(&self) -> Vec<String> {
        self.shown(|freshness| *freshness != Freshness::Current)
    }

    /// The proofs whose shown freshness is `wanted`, in name order.
    pub(super) fn shown(&self, wanted: impl Fn(&Freshness) -> bool) -> Vec<String> {
        let report = self.host.service.workspace_report();
        let files = report.files.iter().filter(|file| wanted(&file.freshness));
        files
            .filter_map(|file| paths::file_name_of(Path::new(&file.file_path)).map(str::to_owned))
            .collect()
    }

    /// Wait until every shown result is current again; returns what was checked.
    pub(super) fn settled(&self) -> anyhow::Result<Vec<String>> {
        self.wait(|| self.retired().is_empty())?;
        let mut checks = self.zeno.checks.set(Vec::new());
        checks.sort();
        Ok(checks)
    }

    /// Wait until `done`.
    pub(super) fn wait(&self, done: impl Fn() -> bool) -> anyhow::Result<()> {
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
pub(super) fn linked(real: &Path) -> anyhow::Result<PathBuf> {
    let link = real.with_file_name("Linked");
    std::os::unix::fs::symlink(real, &link)?;
    Ok(link)
}

/// Windows needs a privilege to make links.
#[cfg(not(unix))]
pub(super) fn linked(real: &Path) -> anyhow::Result<PathBuf> {
    Ok(real.to_path_buf())
}
