//! Watched-file reloads retire identities a racing pull minted, reopen what each
//! compiler opened, replay only the buffers its graph owned, and leave restore
//! outputs a compiler's own open consumed alone.
//! [DIAG-LSP-REFRESH] [DIAG-TRUTH-RECOVERY] [DIAG-RESTORE]
use super::*;
use serde_json::json;

#[path = "changes_rescan_tests.rs"]
mod rescan;

#[path = "changes_reload_tests.rs"]
mod reload;

#[path = "changes_consumed_tests.rs"]
mod consumed;

#[path = "changes_gate_tests.rs"]
mod gate;

#[path = "changes_gone_tests.rs"]
mod gone;

#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
mod contract {
    use super::*;
    use std::time::{Duration, Instant, SystemTime};

    use anyhow::Context;

    use crate::config::DiagnosticsConfig;
    use crate::configuration::Configuration;
    use crate::pull_diagnostics::state;
    use crate::sidecar::fake_compiler::{Fake, answering, empty};
    use crate::tree_sitter_parse::LangId;
    use crate::workspace_open::{SolutionChoice, open_workspace};

    /// A compiler graph holding `paths`, as `workspace/diagnostics/documents` reports it.
    fn documents(paths: &[&str]) -> Vec<u8> {
        let entries: Vec<_> = paths.iter().map(|path| (*path, "Project.csproj")).collect();
        graph(&entries)
    }

    /// A compiler graph of `(source, project file)` pairs.
    pub(super) fn graph(entries: &[(&str, &str)]) -> Vec<u8> {
        let documents: Vec<_> = entries
            .iter()
            .map(|(source, project)| (*source, "Project", *project))
            .collect();
        rmp_serde::to_vec(&documents).unwrap_or_default()
    }

    /// An open of selection `generation` that no editor request tags.
    fn pick(generation: u64) -> crate::solution_load::Pick {
        crate::solution_load::Pick {
            generation,
            load_id: 0,
        }
    }

    /// How many workspaces the compiler has been asked to open.
    fn opens(received: &[(String, Vec<u8>)]) -> usize {
        received
            .iter()
            .filter(|(method, _)| method == "workspace/open")
            .count()
    }

    /// A pull-mode connection's diagnostics session over `compiler`.
    fn pull_session(host: &Host, runtime: &tokio::runtime::Runtime, compiler: &Fake) -> Result<()> {
        pull_session_over(host, runtime, [Some(&compiler.manager), None])
    }

    /// A pull connection whose compiler initially holds no project documents.
    fn empty_compiler(host: &Host, runtime: &tokio::runtime::Runtime) -> Result<Fake> {
        let compiler = Fake::connect(host, runtime, answering(empty()));
        pull_session(host, runtime, &compiler)?;
        Ok(compiler)
    }

    /// A pull-mode connection's diagnostics session over both compilers.
    pub(super) fn pull_session_over(
        host: &Host,
        runtime: &tokio::runtime::Runtime,
        compilers: [Option<&Arc<SidecarManager>>; 2],
    ) -> Result<()> {
        state::shutdown(host);
        let capabilities: lsp_types::ClientCapabilities =
            serde_json::from_value(json!({"textDocument":{"diagnostic":{}}}))?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        state::initialize(
            host,
            &capabilities,
            &DiagnosticsConfig::default(),
            runtime,
            compilers,
            sender,
        )
    }

    /// Initialization's transition: record `workspace` as the selection, then
    /// open it in `compiler`.
    pub(super) fn select_and_open(
        host: &Host,
        runtime: &tokio::runtime::Runtime,
        compiler: &Fake,
        workspace: &str,
    ) -> Result<()> {
        state::select_workspace(host, workspace)?;
        runtime.block_on(open_workspace(&compiler.manager, workspace))
    }

    /// One watched-file event for `path`.
    fn event(path: &str, typ: FileChangeType) -> Result<FileEvent> {
        Ok(FileEvent {
            uri: paths::path_to_lsp_uri(path)?,
            typ,
        })
    }

    /// Run one reload pass of the background worker.
    fn apply(
        host: &Host,
        runtime: &tokio::runtime::Runtime,
        compiler: &Fake,
        batch: &ReloadBatch,
    ) -> Result<()> {
        apply_over(host, runtime, [Some(&compiler.manager), None], batch)
    }

    /// Run one reload pass of the background worker over both compilers.
    pub(super) fn apply_over(
        host: &Host,
        runtime: &tokio::runtime::Runtime,
        compilers: [Option<&Arc<SidecarManager>>; 2],
        batch: &ReloadBatch,
    ) -> Result<()> {
        let (sender, _receiver) = crossbeam_channel::unbounded();
        runtime.block_on(apply_batch(host, batch, compilers, &sender))
    }

    pub(super) fn rescan() -> ReloadBatch {
        ReloadBatch {
            rescan: true,
            changes: Vec::new(),
            restore: true,
        }
    }

    /// A pull that reached the compiler between a watched edit and the
    /// closed-file synchronization memoized pre-edit text under the identity it
    /// saw; the completed synchronization retires that identity.
    #[test]
    fn a_completed_disk_sync_retires_identities_minted_before_it() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("Closed.cs");
        std::fs::write(&source, "class Closed { int Value => 42; }")?;
        let path = source.to_string_lossy().into_owned();
        let known = documents(&[&path]);
        let compiler = Fake::connect(host, &runtime, answering(known));
        pull_session(host, &runtime, &compiler)?;
        // The watched event supersedes pending work before its batch runs.
        state::invalidate(host)?;
        let racing = state::store(host)?.result_id(0);
        let batch = ReloadBatch {
            rescan: false,
            changes: vec![event(&path, FileChangeType::CHANGED)?],
            restore: false,
        };
        apply(host, &runtime, &compiler, &batch)?;

        let synced = compiler.since(0, "textDocument/didClose")?;
        assert_eq!(
            synced.len(),
            1,
            "the closed file's disk text reached the compiler"
        );
        assert!(
            compiler.opened(0)?.is_empty(),
            "a known source edited in place needs no reload"
        );
        assert_ne!(
            state::store(host)?.result_id(0),
            racing,
            "a pull that ran before the synchronization can no longer be answered unchanged"
        );
        Ok(())
    }

    /// A reload reopens the workspace and replays the open buffers the
    /// compiler's previous graph owned, so an owner adopted for an open file
    /// survives it; a document the selection excluded is never handed back to
    /// owner adoption.
    #[test]
    fn a_reload_replays_only_the_buffers_its_previous_graph_owned() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tempfile::tempdir()?;
        let [owned, adopted, excluded] = ["Owned.cs", "Adopted.cs", "Excluded.cs"]
            .map(|name| dir.path().join(name).to_string_lossy().into_owned());
        // The graph holds the adopted owner's source until a reload replaces it.
        let (before, after) = (documents(&[&owned, &adopted]), documents(&[&owned]));
        let compiler = Fake::connect(
            host,
            &runtime,
            Arc::new(move |method, received| match method {
                "workspace/diagnostics/documents" if opens(received) < 2 => before.clone(),
                "workspace/diagnostics/documents" => after.clone(),
                _ => empty(),
            }),
        );
        pull_session(host, &runtime, &compiler)?;
        let vfs = &host.vfs;
        for path in [&owned, &adopted, &excluded] {
            vfs.open(paths::path_to_lsp_uri(path)?, 1, "class C {}".to_owned());
        }
        let workspace = dir.path().join("W.sln").to_string_lossy().into_owned();
        let (sender, notifications) = crossbeam_channel::unbounded();
        crate::pull_diagnostics::events::start([None, Some(&compiler.manager)], &runtime, &sender);
        select_and_open(host, &runtime, &compiler, &workspace)?;
        let _initial_ready = notifications.recv_timeout(Duration::from_secs(5))?;
        let mark = compiler.mark()?;
        let sidecars = [Some(&compiler.manager), None];
        runtime.block_on(apply_batch(host, &rescan(), sidecars, &sender))?;
        let Message::Notification(progress) = notifications.recv_timeout(Duration::from_secs(5))?
        else {
            anyhow::bail!("a watcher reopen must emit a progress notification")
        };
        assert_eq!(progress.method, crate::load_progress::METHOD);
        assert_eq!(
            progress.params,
            json!({"language": "csharp", "phase": "ready", "solutionPath": workspace}),
            "a watcher reopen settles the editor's progress"
        );

        let replayed = compiler.replayed(mark)?;
        assert_eq!(
            compiler.opened(mark)?,
            [workspace],
            "the same workspace reopens"
        );
        assert!(
            replayed.contains(&owned),
            "the graph's own buffer is replayed"
        );
        assert!(
            replayed.contains(&adopted),
            "an owner adopted for an open file survives the reload"
        );
        assert!(
            !replayed.contains(&excluded),
            "a document outside the graph never re-adopts its owner"
        );
        Ok(())
    }

    /// The solution chosen in settings is the one the next reload reopens, and
    /// the diagnostics selection follows it.
    #[test]
    fn a_settings_switch_survives_the_next_reload() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join("app"))?;
        for name in ["A.sln", "B.sln"] {
            std::fs::write(dir.path().join("app").join(name), "")?;
        }
        let compiler = Fake::connect(host, &runtime, Arc::new(|_, _| empty()));
        pull_session(host, &runtime, &compiler)?;
        let mut configuration = Configuration::new(dir.path().to_path_buf());
        configuration.update(&json!({"sharplsp":{"csharp":{"solution_path":"app/A.sln"}}}))?;
        let (client, _receiver) = crossbeam_channel::unbounded();
        let mut choice = SolutionChoice::new(
            Some(dir.path()),
            None,
            &configuration.config()?,
            &client,
            true,
        );
        let first = choice
            .target()
            .context("solution A")?
            .to_string_lossy()
            .into_owned();
        select_and_open(host, &runtime, &compiler, &first)?;

        configuration.update(&json!({"sharplsp":{"csharp":{"solution_path":"app/B.sln"}}}))?;
        choice.settings_changed(
            host,
            &configuration,
            [Some(&compiler.manager), None],
            &runtime,
        );
        let second = choice
            .target()
            .context("solution B")?
            .to_string_lossy()
            .into_owned();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !compiler.opened(0)?.contains(&second) {
            assert!(Instant::now() < deadline, "the settings change opens B");
            std::thread::sleep(Duration::from_millis(20));
        }
        let mark = compiler.mark()?;
        // A rescan reloads only what changed since its open (#153): once that
        // open has completed (it holds the workspace until then), edit B, past
        // the coarse clock Linux stamps files from.
        drop(runtime.block_on(compiler.manager.lock_workspace()));
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&second, "edited")?;
        apply(host, &runtime, &compiler, &rescan())?;

        assert_eq!(
            compiler.opened(mark)?,
            std::slice::from_ref(&second),
            "the reload reopens B"
        );
        assert_eq!(
            state::workspace(host)?,
            Some(second),
            "the diagnostics selection follows the solution settings chose"
        );
        Ok(())
    }

    /// Restore outputs a compiler's own open wrote were consumed by that open;
    /// only a later restore, or their removal, reloads it, and that reload never
    /// restores again.
    #[test]
    fn restore_outputs_reload_only_when_written_after_the_last_open() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join("App").join("obj"))?;
        let assets = dir
            .path()
            .join("App")
            .join("obj")
            .join("project.assets.json");
        std::fs::write(&assets, "{}")?;
        let assets = assets.to_string_lossy().into_owned();
        let app = dir.path().join("App");
        let loaded = graph(&[(
            &app.join("Program.cs").to_string_lossy(),
            &app.join("App.csproj").to_string_lossy(),
        )]);
        let compiler = Fake::connect(host, &runtime, answering(loaded));
        pull_session(host, &runtime, &compiler)?;
        let workspace = dir.path().join("W.sln").to_string_lossy().into_owned();
        select_and_open(host, &runtime, &compiler, &workspace)?;
        let mark = compiler.mark()?;
        let touched = [event(&assets, FileChangeType::CHANGED)?];
        apply(host, &runtime, &compiler, &batch_of(&touched)?)?;
        assert!(
            compiler.opened(mark)?.is_empty(),
            "the open's own restore outputs need no second load"
        );

        // An external restore rewrites the assets after the open.
        std::fs::File::options()
            .write(true)
            .open(&assets)?
            .set_modified(SystemTime::now() + Duration::from_secs(2))?;
        apply(host, &runtime, &compiler, &batch_of(&touched)?)?;
        assert_eq!(
            compiler.opened(mark)?,
            [workspace],
            "an external restore reloads"
        );
        let configured = compiler.since(mark, "diagnostics/configure")?;
        let (_, _, restores, debounce_ms, _scripts) =
            rmp_serde::from_slice::<(bool, bool, bool, u64, Vec<String>)>(
                configured
                    .last()
                    .context("the reload configures diagnostics")?,
            )?;
        assert!(
            !restores,
            "the reload uses the restored outputs without restoring again"
        );
        assert_eq!(
            debounce_ms,
            host.requests.debounce_ms.get(),
            "the directive reload window is `server.debounce_ms` [SCRIPT-RELOAD]"
        );
        // Removing the outputs (`dotnet clean`) reloads, still without restoring:
        // a restore here would rewrite them and feed the next batch.
        std::fs::remove_file(&assets)?;
        let removed = [event(&assets, FileChangeType::DELETED)?];
        apply(host, &runtime, &compiler, &batch_of(&removed)?)?;
        assert_eq!(compiler.opened(mark)?.len(), 2, "removed outputs reload");
        assert!(
            !restore_required(false, &removed)?,
            "removed outputs never restore"
        );
        Ok(())
    }

    /// A project appearing beside the loaded solution (its inherited
    /// configuration, project file, source and restore) reloads no compiler
    /// whose graph does not include it. A compiler opened on a folder reloads
    /// for a new project file of its language beneath it, and an edit to a
    /// loaded project file reloads the compiler that loaded it.
    /// [DIAG-LSP-REFRESH] [DIAG-ARCHITECTURE-SCOPE]
    #[test]
    fn changes_reload_only_the_compilers_whose_graph_they_concern() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tempfile::tempdir()?;
        let path = |relative: &str| dir.path().join(relative).to_string_lossy().into_owned();
        for directory in ["App", "Scratch/obj"] {
            std::fs::create_dir_all(dir.path().join(directory))?;
        }
        let project = path("App/App.csproj");
        let loaded = graph(&[(&path("App/Program.cs"), &project)]);
        let csharp = Fake::connect_as(host, &runtime, LangId::CSharp, answering(loaded));
        let fsharp = Fake::connect_as(host, &runtime, LangId::FSharp, Arc::new(|_, _| empty()));
        let compilers = [Some(&csharp.manager), Some(&fsharp.manager)];
        pull_session_over(host, &runtime, compilers)?;
        select_and_open(host, &runtime, &csharp, &path("W.sln"))?;
        runtime.block_on(open_workspace(
            &fsharp.manager,
            &dir.path().to_string_lossy(),
        ))?;
        let marks = [csharp.mark()?, fsharp.mark()?];
        let mut changes = Vec::new();
        for (relative, typ) in [
            ("Scratch/Directory.Build.props", FileChangeType::CREATED),
            ("Scratch/Scratch.csproj", FileChangeType::CREATED),
            ("Scratch/Program.cs", FileChangeType::CREATED),
            ("Scratch/obj/project.assets.json", FileChangeType::CHANGED),
        ] {
            std::fs::write(path(relative), "{}")?;
            changes.push(event(&path(relative), typ)?);
        }
        let scratch = ReloadBatch {
            rescan: false,
            restore: restore_required(false, &changes)?,
            changes,
        };
        apply_over(host, &runtime, compilers, &scratch)?;
        assert!(
            csharp.opened(marks[0])?.is_empty(),
            "a project outside the loaded solution reloads no C# compiler"
        );
        assert!(
            fsharp.opened(marks[1])?.is_empty(),
            "nor the folder's F# compiler, for a C# project"
        );

        std::fs::write(path("Scratch/Scratch.fsproj"), "<Project/>")?;
        let fsproj = [event(
            &path("Scratch/Scratch.fsproj"),
            FileChangeType::CREATED,
        )?];
        apply_over(host, &runtime, compilers, &batch_of(&fsproj)?)?;
        assert!(
            csharp.opened(marks[0])?.is_empty(),
            "an F# project is not C#'s"
        );
        assert_eq!(
            fsharp.opened(marks[1])?.len(),
            1,
            "the folder compiler finds it"
        );

        let edited = [event(&project, FileChangeType::CHANGED)?];
        apply_over(host, &runtime, compilers, &batch_of(&edited)?)?;
        assert_eq!(
            csharp.opened(marks[0])?.len(),
            1,
            "its own project reloads C#"
        );
        assert_eq!(fsharp.opened(marks[1])?.len(), 1, "and not the F# compiler");
        Ok(())
    }

    /// A picked solution whose open finishes after the policy changed leaves the
    /// compiler on the live policy, never the one captured when it was picked:
    /// a stale opt-in restored the next pick despite an opt-out. [DIAG-RESTORE] [DIAG-CONFIG]
    #[test]
    fn a_pick_finishing_after_a_policy_change_keeps_the_live_policy() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let compiler = empty_compiler(host, &runtime)?;
        for (index, live) in [false, true, false].into_iter().enumerate() {
            let target = format!("/w/Picked{index}.sln");
            let generation = state::select_workspace_with_generation(host, &target)?;
            let captured = state::configuration(host);
            let changed = DiagnosticsConfig {
                auto_restore_on_open: live,
                analyzers_enabled: live,
                ..captured.clone()
            };
            state::configure(host, &changed)?;
            let mark = compiler.mark()?;
            let (sender, _receiver) = crossbeam_channel::unbounded();
            let picked = Arc::clone(&compiler.manager);
            runtime.block_on(crate::solution_load::open_solution(
                picked,
                &target,
                pick(generation),
                None,
                sender,
            ));
            assert_eq!(compiler.opened(mark)?, [target], "the pick opens");
            let configured = compiler.since(mark, "diagnostics/configure")?;
            let (analyzers, _, restores, _, _) =
                rmp_serde::from_slice::<(bool, bool, bool, u64, Vec<String>)>(
                    configured.last().context("the pick configures")?,
                )?;
            assert_eq!(restores, live, "the compiler keeps the live restore policy");
            assert_eq!(analyzers, live, "and the live analyzer policy");
        }
        Ok(())
    }

    /// A slow read-ahead can finish after the next pick already opened its compiler.
    /// Releasing it cannot install the old workspace. [PERF-PROGRESSIVE-LOAD]
    #[test]
    fn a_superseded_pick_cannot_reopen_its_compiler() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let compiler = empty_compiler(host, &runtime)?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let mark = compiler.mark()?;
        let older = state::select_workspace_with_generation(host, "/w/Older.sln")?;
        let latest = state::select_workspace_with_generation(host, "/w/Latest.sln")?;
        let open = |target, generation| {
            runtime.block_on(crate::solution_load::open_solution(
                Arc::clone(&compiler.manager),
                target,
                pick(generation),
                None,
                sender.clone(),
            ));
        };
        open("/w/Latest.sln", latest);
        open("/w/Older.sln", older);
        assert_eq!(compiler.opened(mark)?, ["/w/Latest.sln"]);
        assert_eq!(state::workspace(host)?.as_deref(), Some("/w/Latest.sln"));
        Ok(())
    }

    /// Re-picking an unchanged solution in the same generation is a no-op,
    /// while a restore-policy toggle or an `A -> B -> A` return visit reopens.
    #[test]
    fn held_solution_skips_same_generation_but_reopens_on_policy_or_round_trip() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let compiler = empty_compiler(host, &runtime)?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let target = "/w/Held.sln";
        let g1 = state::select_workspace_with_generation(host, target)?;
        let open = |generation| {
            runtime.block_on(crate::solution_load::open_solution(
                Arc::clone(&compiler.manager),
                target,
                pick(generation),
                None,
                sender.clone(),
            ));
        };
        let mark = compiler.mark()?;
        open(g1);
        assert_eq!(compiler.opened(mark)?.len(), 1, "initial open runs once");
        let after_first = compiler.mark()?;
        open(g1);
        assert!(
            compiler.opened(after_first)?.is_empty(),
            "same generation and restore policy skips redundant reload"
        );
        let current = state::configuration(host);
        state::configure(
            host,
            &DiagnosticsConfig {
                auto_restore_on_open: !current.auto_restore_on_open,
                ..current
            },
        )?;
        open(g1);
        assert_eq!(
            compiler.opened(after_first)?.len(),
            1,
            "restore policy toggle must reopen even in the same generation"
        );
        let after_policy = compiler.mark()?;
        let _other = state::select_workspace_with_generation(host, "/w/Other.sln")?;
        let g3 = state::select_workspace_with_generation(host, target)?;
        open(g3);
        assert_eq!(
            compiler.opened(after_policy)?.len(),
            1,
            "returning to a solution after switching away advances generation and reopens"
        );
        Ok(())
    }

    /// The editor's pick of the solution the host already selected at startup
    /// keeps the selection's generation, so the opens it spawned stay current and
    /// nothing is invalidated; a different pick, then a return, each move it on.
    /// [PERF-PROGRESSIVE-LOAD]
    #[test]
    fn picking_the_selected_solution_again_keeps_its_generation() -> Result<()> {
        let host = &Host::default();
        let runtime = tokio::runtime::Runtime::new()?;
        let _compiler = empty_compiler(host, &runtime)?;
        let first = state::select_workspace_with_generation(host, "/w/Same.sln")?;
        let again = state::select_workspace_with_generation(host, "/w/Same.sln")?;
        assert_eq!(
            again, first,
            "re-picking the selected solution keeps its generation"
        );
        assert!(
            state::is_current_workspace(host, first),
            "its startup opens stay current"
        );
        let other = state::select_workspace_with_generation(host, "/w/Other.sln")?;
        assert_ne!(other, first, "another solution moves the generation on");
        assert!(
            !state::is_current_workspace(host, first),
            "and supersedes the old opens"
        );
        let back = state::select_workspace_with_generation(host, "/w/Same.sln")?;
        assert_ne!(
            back, first,
            "returning is a new selection, never the old one"
        );
        assert_ne!(back, other);
        assert_eq!(state::workspace(host)?.as_deref(), Some("/w/Same.sln"));
        Ok(())
    }

    /// A batch of `changes`, with the restore requirement the watcher computes.
    pub(super) fn batch_of(changes: &[FileEvent]) -> Result<ReloadBatch> {
        Ok(ReloadBatch {
            rescan: false,
            changes: changes.to_vec(),
            restore: restore_required(false, changes)?,
        })
    }
}
