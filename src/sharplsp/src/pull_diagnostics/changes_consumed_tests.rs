//! One change reloads a compiler once (#743). The open a change caused has read
//! it, so announcing it again — a second watcher, a late event, a rescan — reloads
//! nothing, and build output that no restore wrote never reloads at all.
//! [DIAG-LSP-REFRESH] [DIAG-RESTORE]
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use lsp_types::{FileChangeType, FileEvent};

use super::contract::{apply_over, batch_of, graph, pull_session_over, rescan, select_and_open};
use super::rescan::{workspace, write_later};
use crate::host_state::Host;
use crate::paths;
use crate::sidecar::fake_compiler::{Answers, Fake, empty};
use crate::tree_sitter_parse::LangId;

/// How often each change is announced again once its reload completed.
const REPEATS: usize = 3;

/// One compiler over a workspace on disk, open and idle.
struct Session {
    /// The workspace.
    dir: tempfile::TempDir,
    /// The compiler that opened it.
    compiler: Fake,
    /// The connection's root.
    host: Host,
    /// Drives the reload worker's passes.
    runtime: tokio::runtime::Runtime,
    /// Which slot the compiler answers for.
    language: LangId,
}

/// A compiler that loads `App/Program` and `App/Extra` while they exist, as an SDK
/// project does, and never the source `App/Skipped` its project leaves out.
fn compiling(root: &Path, extension: &str) -> Answers {
    let project = root.join(format!("App/App.{extension}proj"));
    let sources = ["Program", "Extra"].map(|name| root.join(format!("App/{name}.{extension}")));
    Arc::new(move |method, _| {
        if method != "workspace/diagnostics/documents" {
            return empty();
        }
        let project = project.to_string_lossy();
        let present: Vec<_> = sources
            .iter()
            .filter(|source| source.exists())
            .map(|source| source.to_string_lossy().into_owned())
            .collect();
        let entries: Vec<_> = present.iter().map(|s| (s.as_str(), &*project)).collect();
        graph(&entries)
    })
}

impl Session {
    /// Open the workspace of `language`, whose sources end in `extension`.
    fn open(language: LangId, extension: &str) -> Result<Self> {
        let project = format!("App/App.{extension}proj");
        let named = |name: &str| format!("App/{name}.{extension}");
        let dir = workspace(&[
            (&project, "<Project/>"),
            (&named("Program"), "one"),
            (&named("Extra"), "two"),
            (&named("Skipped"), "left out"),
            ("App/Compiler.props", "<Project/>"),
            ("Directory.Build.props", "<Project/>"),
            ("App/obj/project.assets.json", "{}"),
        ])?;
        let host = Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let answers = compiling(dir.path(), extension);
        let compiler = Fake::connect_as(&host, &runtime, language, answers);
        let session = Self {
            dir,
            compiler,
            host,
            runtime,
            language,
        };
        pull_session_over(&session.host, &session.runtime, session.compilers())?;
        let target = session.path(&project).to_string_lossy().into_owned();
        select_and_open(&session.host, &session.runtime, &session.compiler, &target)?;
        Ok(session)
    }

    /// The compiler in the slot of its language.
    fn compilers(&self) -> [Option<&Arc<crate::sidecar::manager::SidecarManager>>; 2] {
        let manager = Some(&self.compiler.manager);
        match self.language {
            LangId::FSharp => [None, manager],
            LangId::CSharp | LangId::Razor | LangId::Template => [manager, None],
        }
    }

    /// A file of the workspace.
    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    /// How many times the compiler opened its workspace while `batch` ran.
    fn reloads(&self, batch: &super::ReloadBatch) -> Result<usize> {
        let mark = self.compiler.mark()?;
        apply_over(&self.host, &self.runtime, self.compilers(), batch)?;
        Ok(self.compiler.opened(mark)?.len())
    }

    /// Announce `relative` as `typ` and count the reloads.
    fn announce(&self, relative: &str, typ: FileChangeType) -> Result<usize> {
        let uri = paths::path_to_lsp_uri(&self.path(relative).to_string_lossy())?;
        self.reloads(&batch_of(&[FileEvent { uri, typ }])?)
    }

    /// Announce `relative` again, then lose events, and assert neither reloads.
    fn assert_consumed(&self, relative: &str, typ: FileChangeType) -> Result<()> {
        for repeat in 1..=REPEATS {
            let reloads = self.announce(relative, typ)?;
            assert_eq!(reloads, 0, "{relative}: announcement {repeat} once read");
        }
        assert_eq!(
            self.reloads(&rescan())?,
            0,
            "{relative}: a rescan once read"
        );
        Ok(())
    }
}

/// Every compiler with the extension of its sources, F# first.
const COMPILERS: [(LangId, &str); 2] = [(LangId::FSharp, "fs"), (LangId::CSharp, "cs")];

/// An edit to the project or to configuration beside or above it reloads once,
/// whether or not its name is one `MSBuild` inherits, and an announcement of a file
/// the open already read reloads nothing.
#[test]
fn an_edited_input_reloads_once_however_often_it_is_announced() -> Result<()> {
    for (language, extension) in COMPILERS {
        let session = Session::open(language, extension)?;
        let project = format!("App/App.{extension}proj");
        for input in [&project, "App/Compiler.props", "Directory.Build.props"] {
            session.assert_consumed(input, FileChangeType::CHANGED)?;
            for edit in [
                "<Project><!-- a --></Project>",
                "<Project><!-- b --></Project>",
            ] {
                write_later(&session.path(input), edit)?;
                let reloads = session.announce(input, FileChangeType::CHANGED)?;
                assert_eq!(reloads, 1, "{input}: the edit reloads");
                session.assert_consumed(input, FileChangeType::CHANGED)?;
            }
        }
        write_later(&session.path("App/Added.targets"), "<Project/>")?;
        let reloads = session.announce("App/Added.targets", FileChangeType::CREATED)?;
        assert_eq!(reloads, 1, "configuration the open never read reloads");
        session.assert_consumed("App/Added.targets", FileChangeType::CREATED)?;
    }
    Ok(())
}

/// Removing an input reloads once: the open after it ran without the file.
#[test]
fn a_removed_input_reloads_once_however_often_it_is_announced() -> Result<()> {
    for (language, extension) in COMPILERS {
        let session = Session::open(language, extension)?;
        let source = format!("App/Extra.{extension}");
        for input in [
            &source,
            "App/Compiler.props",
            "Directory.Build.props",
            "App/obj/project.assets.json",
        ] {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::remove_file(session.path(input))?;
            let reloads = session.announce(input, FileChangeType::DELETED)?;
            assert_eq!(reloads, 1, "{input}: the removal reloads");
            session.assert_consumed(input, FileChangeType::DELETED)?;
        }
    }
    Ok(())
}

/// A source the project leaves out reloads when it arrives, since only the
/// compiler can tell whether it is compiled, and never again for the same arrival.
#[test]
fn a_source_the_project_leaves_out_reloads_only_when_it_arrives() -> Result<()> {
    for (language, extension) in COMPILERS {
        let session = Session::open(language, extension)?;
        let skipped = format!("App/Skipped.{extension}");
        for typ in [FileChangeType::CREATED, FileChangeType::CHANGED] {
            let reloads = session.announce(&skipped, typ)?;
            assert_eq!(reloads, 0, "{skipped}: the open already left it out");
        }
        let arrived = format!("App/Nested/Arrived.{extension}");
        write_later(&session.path(&arrived), "new")?;
        let reloads = session.announce(&arrived, FileChangeType::CREATED)?;
        assert_eq!(reloads, 1, "a source that arrived reloads");
        session.assert_consumed(&arrived, FileChangeType::CREATED)?;
        write_later(&session.path(&arrived), "saved in place")?;
        let reloads = session.announce(&arrived, FileChangeType::CHANGED)?;
        assert_eq!(reloads, 0, "saving a source left out changes no project");
    }
    Ok(())
}

/// Project and configuration files a build unpacks or copies beneath `obj` and
/// `bin` are no restore outputs: this repository's own build writes such a tree.
#[test]
fn build_output_no_restore_wrote_never_reloads() -> Result<()> {
    for (language, extension) in COMPILERS {
        let session = Session::open(language, extension)?;
        for output in [
            "App/obj/pinned-source/Directory.Build.props",
            "App/obj/pinned-source/global.json",
            "App/obj/pinned-source/src/Core.fsproj",
            "App/obj/pinned-source/Core.sln",
            "App/bin/Debug/net10.0/Fixtures/App.csproj",
            "App/bin/Debug/net10.0/Microsoft.FSharp.Targets",
        ] {
            write_later(&session.path(output), "<Project/>")?;
            let reloads = session.announce(output, FileChangeType::CREATED)?;
            assert_eq!(reloads, 0, "{output} is build output");
        }
        for output in [
            format!("App/obj/App.{extension}proj.nuget.g.props"),
            format!("App/obj/App.{extension}proj.nuget.g.targets"),
            "App/obj/project.assets.json".to_owned(),
        ] {
            write_later(&session.path(&output), "<Project/>")?;
            let reloads = session.announce(&output, FileChangeType::CHANGED)?;
            assert_eq!(reloads, 1, "{output}: an outside restore reloads");
            session.assert_consumed(&output, FileChangeType::CHANGED)?;
        }
    }
    Ok(())
}

/// A folder workspace reads every solution and project beneath it: each edit
/// reloads once, the other language's project never does, and nothing a build
/// unpacks beneath `obj` counts as a project of the folder.
#[test]
fn a_folder_workspace_reloads_once_per_edit_and_never_for_unpacked_projects() -> Result<()> {
    for (language, extension) in COMPILERS {
        let session = Session::open(language, extension)?;
        let other = if extension == "fs" { "cs" } else { "fs" };
        write_later(&session.path("All.sln"), "sln")?;
        write_later(
            &session.path(&format!("Lib/Lib.{extension}proj")),
            "<Project/>",
        )?;
        write_later(
            &session.path(&format!("Peer/Peer.{other}proj")),
            "<Project/>",
        )?;
        let folder = session.path("").to_string_lossy().into_owned();
        select_and_open(&session.host, &session.runtime, &session.compiler, &folder)?;
        for input in ["All.sln".to_owned(), format!("Lib/Lib.{extension}proj")] {
            session.assert_consumed(&input, FileChangeType::CHANGED)?;
            write_later(&session.path(&input), "edited")?;
            let reloads = session.announce(&input, FileChangeType::CHANGED)?;
            assert_eq!(reloads, 1, "{input}: the edit reloads");
            session.assert_consumed(&input, FileChangeType::CHANGED)?;
        }
        for input in [
            format!("Peer/Peer.{other}proj"),
            format!("App/obj/pinned-source/Core.{extension}proj"),
            "App/obj/pinned-source/Core.sln".to_owned(),
        ] {
            write_later(&session.path(&input), "<Project><!-- c --></Project>")?;
            session.assert_consumed(&input, FileChangeType::CHANGED)?;
        }
    }
    Ok(())
}
