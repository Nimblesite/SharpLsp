//! Editors that take pushed diagnostics: a source, or a whole folder holding
//! a project, that leaves a compiler's graph after a watched change has what
//! was published for it cleared, and the sources that stay are published
//! again and never cleared. F# and C#.
//! [DIAG-LSP-REFRESH] [DIAG-PUSH-GATE] (#636)
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossbeam_channel::{Receiver, Sender};
use lsp_server::Message;
use lsp_types::{FileChangeType, FileEvent, PublishDiagnosticsParams};

use super::apply_batch;
use super::contract::{batch_of, graph, select_and_open};
use super::rescan::workspace;
use crate::config::DiagnosticsConfig;
use crate::host_state::Host;
use crate::paths;
use crate::pull_diagnostics::state;
use crate::sidecar::fake_compiler::{Answers, Fake, empty};
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::LangId;

/// How long a publication may take to arrive.
const PATIENCE: Duration = Duration::from_secs(10);

/// The C# sources and their projects: `Gone.cs` is deleted alone, `Open.cs`
/// is deleted while an editor holds it, and `Lib` vanishes whole.
const CSHARP: [(&str, &str); 5] = [
    ("App/Kept.cs", "App/App.csproj"),
    ("App/Gone.cs", "App/App.csproj"),
    ("App/Open.cs", "App/App.csproj"),
    ("Lib/One.cs", "Lib/Lib.csproj"),
    ("Lib/Two.cs", "Lib/Lib.csproj"),
];

/// The F# sources and their projects: `Gone.fs` is deleted alone, `Open.fs`
/// is deleted while an editor holds it, and `FsLib` vanishes whole.
const FSHARP: [(&str, &str); 5] = [
    ("Fs/Kept.fs", "Fs/Fs.fsproj"),
    ("Fs/Gone.fs", "Fs/Fs.fsproj"),
    ("Fs/Open.fs", "Fs/Fs.fsproj"),
    ("FsLib/One.fs", "FsLib/FsLib.fsproj"),
    ("FsLib/Two.fs", "FsLib/FsLib.fsproj"),
];

/// One finding, as a compiler reports it for every source it is asked about.
fn finding() -> Vec<u8> {
    let row = (
        "Source", 0_u32, 0_u32, 0_u32, 5_u32, "broken", "Error", "E0001",
    );
    rmp_serde::to_vec(&vec![row]).unwrap_or_default()
}

/// A compiler that loads, at each open, the `(source, project)` pairs whose
/// source exists then, lists them until its next open, and finds one error
/// in every source: what it lists changes only when it reloads.
fn compiler(sources: Vec<(String, String)>) -> Answers {
    let loaded = Mutex::new(Vec::new());
    Arc::new(move |method, _| {
        let Ok(mut loaded) = loaded.lock() else {
            return empty();
        };
        match method {
            "workspace/open" => {
                *loaded = sources
                    .iter()
                    .filter(|(source, _)| Path::new(source).exists())
                    .cloned()
                    .collect();
                empty()
            }
            "workspace/diagnostics/documents" => {
                let entries: Vec<_> = loaded
                    .iter()
                    .map(|(source, project)| (source.as_str(), project.as_str()))
                    .collect();
                graph(&entries)
            }
            "workspace/diagnostics" => finding(),
            _ => empty(),
        }
    })
}

/// What the editor received: every publication in order, as the document
/// and how many findings it carried.
struct Editor {
    /// The connection's outbound messages.
    receiver: Receiver<Message>,
    /// Every publication taken so far.
    published: Vec<(String, usize)>,
}

impl Editor {
    /// Take publications until `settled` holds for everything published from
    /// `mark` on, failing when `what` never comes to hold.
    fn until(&mut self, mark: usize, what: &str, settled: impl Fn(&[(String, usize)]) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !settled(self.from(mark)) {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self.receiver.recv_timeout(left);
            assert!(message.is_ok(), "{what}: {:?}", self.from(mark));
            if let Ok(message) = message {
                self.take(message);
            }
        }
    }

    /// Record `message` when it publishes a document's findings.
    fn take(&mut self, message: Message) {
        let Message::Notification(notification) = message else {
            return;
        };
        if notification.method == "textDocument/publishDiagnostics"
            && let Ok(shown) =
                serde_json::from_value::<PublishDiagnosticsParams>(notification.params)
        {
            self.published
                .push((shown.uri.to_string(), shown.diagnostics.len()));
        }
    }

    /// Everything published from `mark` on, in order.
    fn from(&self, mark: usize) -> &[(String, usize)] {
        self.published.get(mark..).unwrap_or_default()
    }

    /// Assert that, from `mark` on, exactly `expected` was published for
    /// every one of `uris`.
    fn shows(&self, mark: usize, uris: &[String], expected: &[usize], what: &str) {
        let shown = self.from(mark);
        assert!(all_show(shown, uris, expected), "{what}: {shown:?}");
    }
}

/// The finding counts `published` carries for `uri`, in order.
fn counts(published: &[(String, usize)], uri: &str) -> Vec<usize> {
    published
        .iter()
        .filter(|(document, _)| document == uri)
        .map(|(_, findings)| *findings)
        .collect()
}

/// The workspace on disk and both compilers over it, for an editor that takes
/// pushed diagnostics.
struct Site {
    /// Keeps the workspace folder alive.
    dir: tempfile::TempDir,
    /// The C# and then the F# compiler.
    compilers: [Fake; 2],
    /// Where publications are sent.
    sender: Sender<Message>,
    /// What the editor received.
    editor: Editor,
}

impl Site {
    /// Write every source and project, connect both compilers and open the
    /// folder in each.
    fn open(host: &Host, runtime: &tokio::runtime::Runtime) -> Result<Self> {
        let files: Vec<(&str, &str)> = CSHARP
            .iter()
            .chain(&FSHARP)
            .flat_map(|(source, project)| [(*source, "source"), (*project, "<Project/>")])
            .collect();
        let dir = workspace(&files)?;
        let absolute = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            let path = |relative: &str| dir.path().join(relative).to_string_lossy().into_owned();
            pairs.iter().map(|(s, p)| (path(s), path(p))).collect()
        };
        let csharp = Fake::connect(host, runtime, compiler(absolute(&CSHARP)));
        let fsharp = Fake::connect_as(host, runtime, LangId::FSharp, compiler(absolute(&FSHARP)));
        push_session(
            host,
            runtime,
            [Some(&csharp.manager), Some(&fsharp.manager)],
        )?;
        let (sender, receiver) = crossbeam_channel::unbounded();
        let editor = Editor {
            receiver,
            published: Vec::new(),
        };
        let site = Self {
            dir,
            compilers: [csharp, fsharp],
            sender,
            editor,
        };
        site.load(host, runtime, "")?;
        Ok(site)
    }

    /// Open the workspace folder at `relative` in both compilers, as loading
    /// a solution does.
    fn load(&self, host: &Host, runtime: &tokio::runtime::Runtime, relative: &str) -> Result<()> {
        let target = self
            .dir
            .path()
            .join(relative)
            .to_string_lossy()
            .into_owned();
        self.compilers
            .iter()
            .try_for_each(|fake| select_and_open(host, runtime, fake, &target))
    }

    /// The URI of the workspace file at `relative`, as publications name it.
    fn uri(&self, relative: &str) -> Result<String> {
        let path = self.dir.path().join(relative);
        Ok(paths::path_to_lsp_uri(&path.to_string_lossy())?.to_string())
    }

    /// The URIs of the files at `relatives`.
    fn uris(&self, relatives: &[&str]) -> Result<Vec<String>> {
        relatives
            .iter()
            .map(|relative| self.uri(relative))
            .collect()
    }

    /// How many workspaces each compiler has opened so far.
    fn opens(&self) -> Result<[usize; 2]> {
        let [csharp, fsharp] = &self.compilers;
        Ok([csharp.opened(0)?.len(), fsharp.opened(0)?.len()])
    }

    /// Both compilers, as a watched batch takes them.
    fn managers(&self) -> [Option<&Arc<SidecarManager>>; 2] {
        self.compilers.each_ref().map(|fake| Some(&fake.manager))
    }

    /// The first solution-wide publication, as a finished load starts it.
    fn publish_solution(&self, runtime: &tokio::runtime::Runtime) {
        runtime.block_on(async {
            for fake in &self.compilers {
                let (compiler, sender) = (Arc::clone(&fake.manager), self.sender.clone());
                crate::diagnostics::request_solution_in_background(compiler, sender, Vec::new());
            }
        });
    }

    /// Remove each of `relatives` from disk, a file or a whole folder, and
    /// run the watched batch that reports exactly those removals.
    fn remove(
        &self,
        host: &Host,
        runtime: &tokio::runtime::Runtime,
        relatives: &[&str],
    ) -> Result<()> {
        let mut changes = Vec::new();
        for relative in relatives {
            let path = self.dir.path().join(relative);
            if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
            changes.push(FileEvent {
                uri: paths::path_to_lsp_uri(&path.to_string_lossy())?,
                typ: FileChangeType::DELETED,
            });
        }
        let batch = batch_of(&changes)?;
        runtime.block_on(apply_batch(host, &batch, self.managers(), &self.sender))
    }
}

/// A connection whose editor takes pushed diagnostics, over both compilers.
fn push_session(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    compilers: [Option<&Arc<SidecarManager>>; 2],
) -> Result<()> {
    state::shutdown(host);
    let (sender, _receiver) = crossbeam_channel::unbounded();
    let pushed = lsp_types::ClientCapabilities::default();
    let config = DiagnosticsConfig::default();
    state::initialize(host, &pushed, &config, runtime, compilers, sender)?;
    assert!(!state::is_pull(host), "the editor takes pushed diagnostics");
    assert!(config.solution_wide_analysis, "every source is published");
    Ok(())
}

/// Whether `published` holds exactly `expected` for every one of `uris`.
fn all_show(published: &[(String, usize)], uris: &[String], expected: &[usize]) -> bool {
    uris.iter().all(|uri| counts(published, uri) == expected)
}

/// Whether `published` holds at least one publication for every one of `uris`.
fn all_published(published: &[(String, usize)], uris: &[String]) -> bool {
    uris.iter().all(|uri| !counts(published, uri).is_empty())
}

const KEPT: [&str; 2] = ["App/Kept.cs", "Fs/Kept.fs"];
const GONE: [&str; 2] = ["App/Gone.cs", "Fs/Gone.fs"];
const OPEN: [&str; 2] = ["App/Open.cs", "Fs/Open.fs"];
const FOLDERS: [&str; 2] = ["Lib", "FsLib"];
const IN_FOLDERS: [&str; 4] = ["Lib/One.cs", "Lib/Two.cs", "FsLib/One.fs", "FsLib/Two.fs"];

/// The documents the journey follows, by what becomes of them.
struct Documents {
    /// Listed until another workspace is loaded.
    kept: Vec<String>,
    /// Deleted alone.
    gone: Vec<String>,
    /// Deleted while an editor holds them open.
    open: Vec<String>,
    /// Beneath the project folders that vanish whole.
    in_folders: Vec<String>,
}

impl Documents {
    /// The URIs of every followed document in `site`.
    fn of(site: &Site) -> Result<Self> {
        Ok(Self {
            kept: site.uris(&KEPT)?,
            gone: site.uris(&GONE)?,
            open: site.uris(&OPEN)?,
            in_folders: site.uris(&IN_FOLDERS)?,
        })
    }
}

/// Interaction 1 — the loaded solution: every source shows its one finding.
fn loaded(site: &mut Site, runtime: &tokio::runtime::Runtime, documents: &Documents) {
    let Documents {
        kept,
        gone,
        open,
        in_folders,
    } = documents;
    let every: Vec<String> = [&kept[..], &gone[..], &open[..], &in_folders[..]].concat();
    site.publish_solution(runtime);
    let what = "every source published";
    site.editor
        .until(0, what, |shown| all_published(shown, &every));
    assert_eq!(
        site.editor.from(0).len(),
        every.len(),
        "one publication each"
    );
    site.editor.shows(0, &every, &[1], "one finding each");
}

/// Interaction 2 — one source of each language is deleted, and one more
/// while an editor holds it open: the deleted ones are cleared, the open
/// ones answer for themselves, and everything that stays is published again.
fn deleted(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    site: &mut Site,
    documents: &Documents,
) -> Result<()> {
    for uri in &documents.open {
        host.vfs
            .open(uri.parse()?, 1, "held by the editor".to_owned());
    }
    let mark = site.editor.from(0).len();
    site.remove(host, runtime, &[GONE[0], GONE[1], OPEN[0], OPEN[1]])?;
    let stay: Vec<String> = [&documents.kept[..], &documents.in_folders[..]].concat();
    site.editor.until(mark, "deleted sources cleared", |shown| {
        all_published(shown, &documents.gone) && all_published(shown, &stay)
    });
    site.editor
        .shows(mark, &documents.gone, &[0], "cleared, once");
    site.editor
        .shows(mark, &stay, &[1], "published again, never cleared");
    site.editor.shows(
        mark,
        &documents.open,
        &[],
        "an open document answers for itself",
    );
    Ok(())
}

/// Interaction 3 — a folder holding a whole project vanishes for each
/// language in one removal that names none of its sources: every source
/// beneath it is cleared, and nothing already cleared is published again.
fn vanished(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    site: &mut Site,
    documents: &Documents,
) -> Result<()> {
    let mark = site.editor.from(0).len();
    site.remove(host, runtime, &FOLDERS)?;
    site.editor
        .until(mark, "vanished sources cleared", |shown| {
            all_published(shown, &documents.in_folders) && all_published(shown, &documents.kept)
        });
    site.editor
        .shows(mark, &documents.in_folders, &[0], "cleared, once");
    site.editor.shows(
        mark,
        &documents.kept,
        &[1],
        "published again, never cleared",
    );
    site.editor
        .shows(mark, &documents.gone, &[], "what was cleared stays cleared");
    site.editor.shows(
        mark,
        &documents.open,
        &[],
        "the open documents are untouched",
    );
    Ok(())
}

/// Interaction 4 — another workspace is loaded that lists none of the
/// sources the last one showed: each is cleared, and nothing else is
/// published.
fn switched(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    site: &mut Site,
    documents: &Documents,
) -> Result<()> {
    let mark = site.editor.from(0).len();
    for relative in KEPT {
        std::fs::remove_file(site.dir.path().join(relative))?;
    }
    site.load(host, runtime, "App")?;
    site.publish_solution(runtime);
    site.editor
        .until(mark, "the last sources cleared", |shown| {
            all_published(shown, &documents.kept)
        });
    site.editor
        .shows(mark, &documents.kept, &[0], "cleared, once");
    assert_eq!(site.editor.from(mark).len(), KEPT.len(), "only the clears");
    Ok(())
}

#[test]
fn sources_that_leave_a_compilers_graph_have_their_published_findings_cleared() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let mut site = Site::open(host, &runtime)?;
    let documents = Documents::of(&site)?;
    loaded(&mut site, &runtime, &documents);
    let [csharp, fsharp] = site.opens()?;

    deleted(host, &runtime, &mut site, &documents)?;
    assert_eq!(
        site.opens()?,
        [csharp + 1, fsharp + 1],
        "each reloaded once"
    );
    vanished(host, &runtime, &mut site, &documents)?;
    assert_eq!(
        site.opens()?,
        [csharp + 2, fsharp + 2],
        "each reloaded once more"
    );
    switched(host, &runtime, &mut site, &documents)?;
    assert_eq!(
        site.opens()?,
        [csharp + 3, fsharp + 3],
        "each loaded the other workspace"
    );

    let whole = &site.editor;
    whole.shows(
        0,
        &documents.gone,
        &[1, 0],
        "shown at the load, then cleared",
    );
    whole.shows(
        0,
        &documents.in_folders,
        &[1, 1, 0],
        "shown twice, then cleared",
    );
    whole.shows(
        0,
        &documents.kept,
        &[1, 1, 1, 0],
        "shown while listed, then cleared",
    );
    whole.shows(
        0,
        &documents.open,
        &[1],
        "shown at the load, then left to the editor",
    );
    Ok(())
}
