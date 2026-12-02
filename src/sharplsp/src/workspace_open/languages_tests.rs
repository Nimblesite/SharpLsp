//! Unit tests for workspace language detection and unopened-sidecar guards.
//! Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] and [SCRIPT-ROUTE-LAZY].

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;

use super::workspace_languages;

#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
mod contract {
    use super::*;

    /// Write `(relative, contents)` pairs into a fresh temporary directory.
    fn tree(files: &[(&str, &str)]) -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        for (relative, contents) in files {
            let path = dir.path().join(relative);
            if let Some(parent) = crate::paths::directory_of(&path) {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, contents)?;
        }
        Ok(dir)
    }

    #[test]
    fn direct_files_missing_paths_and_malformed_solutions_classify_cleanly() -> Result<()> {
        let dir = tree(&[
            ("App.csproj", "<Project />"),
            ("Lib.fsproj", "<Project />"),
            ("View.cshtml", "<h1>Hi</h1>"),
            ("tool.fsscript", "let x = 1"),
            ("README.md", "# Doc"),
            (
                "Broken.slnx",
                "<Solution><Project /><Project Path=\"App.csproj\" ><Unclosed",
            ),
            (
                "Weird.sln",
                "Project(\"bad\")\nProject(\"{GUID}\") = \"OnlyOneQuote\"\nProject(\"{GUID}\") = \"Eq=Name\", \"Lib\\Lib.FSPROJ\", \"{ID}\"\nProject(\"{GUID}\") = \"Unclosed, \"App.csproj\n",
            ),
        ])?;

        assert_eq!(
            workspace_languages(&dir.path().join("App.csproj")),
            [true, false]
        );
        assert_eq!(
            workspace_languages(&dir.path().join("View.cshtml")),
            [true, false]
        );
        assert_eq!(
            workspace_languages(&dir.path().join("Lib.fsproj")),
            [false, true]
        );
        assert_eq!(
            workspace_languages(&dir.path().join("tool.fsscript")),
            [false, true]
        );
        assert_eq!(
            workspace_languages(&dir.path().join("README.md")),
            [false, false]
        );
        assert_eq!(
            workspace_languages(&dir.path().join("Missing.sln")),
            [false, false]
        );
        assert_eq!(
            workspace_languages(&dir.path().join("Broken.slnx")),
            [true, false]
        );
        assert_eq!(
            workspace_languages(&dir.path().join("Weird.sln")),
            [false, true]
        );
        Ok(())
    }

    #[test]
    fn nested_both_languages_short_circuit_the_folder_walk() -> Result<()> {
        let dir = tree(&[
            ("sub/First.cs", "class First {}"),
            ("sub/Second.fs", "module Second"),
            ("later/Other.rs", "fn main() {}"),
        ])?;
        let mut visited = 0usize;
        let completed = crate::source_walk::visit_files(dir.path(), &mut |_file| {
            visited += 1;
            false
        });
        assert!(
            !completed,
            "a visitor returning false stops the walk immediately"
        );
        assert_eq!(visited, 1, "stopped after the first file");
        assert_eq!(workspace_languages(dir.path()), [true, true]);
        Ok(())
    }

    #[test]
    fn solution_reader_and_cross_language_skip_unopened_sidecars() -> Result<()> {
        use crate::dispatch::solution_reader_sidecar;
        use crate::sidecar::fake_compiler::{empty, Fake};
        use crate::tree_sitter_parse::LangId;

        let runtime = tokio::runtime::Runtime::new()?;
        let csharp = Fake::connect_as(&runtime, LangId::CSharp, Arc::new(|_, _| empty()));
        let fsharp = Fake::connect_as(&runtime, LangId::FSharp, Arc::new(|_, _| empty()));

        // Before either opens, `csharp` is the fallback; once F# opens alone, F# wins.
        let initial = solution_reader_sidecar(Some(&csharp.manager), Some(&fsharp.manager));
        assert!(initial.is_some_and(|picked| Arc::ptr_eq(picked, &csharp.manager)));

        let _already = fsharp.manager.request_workspace_open();
        let fsharp_only = solution_reader_sidecar(Some(&csharp.manager), Some(&fsharp.manager));
        assert!(fsharp_only.is_some_and(|picked| Arc::ptr_eq(picked, &fsharp.manager)));

        // Cross-language reference queries never wake an unopened foreign sidecar.
        let at = crate::utils::SidecarPositionReq {
            file_path: Path::new("Program.fs").to_string_lossy().into_owned(),
            line: 0,
            character: 0,
        };
        let refs = crate::cross_language::foreign_references(
            (&runtime).into(),
            &fsharp.manager,
            Some(&csharp.manager),
            &at,
            true,
        );
        assert!(refs.is_empty());
        assert_eq!(csharp.mark()?, 0, "unopened C# sidecar received nothing");
        Ok(())
    }

    /// Build a `textDocument/didOpen` notification for `path` with `text`.
    fn did_open_notification(path: &Path, text: &str) -> Result<lsp_server::Notification> {
        let uri = crate::paths::path_to_lsp_uri(&path.to_string_lossy())?;
        Ok(lsp_server::Notification::new(
            "textDocument/didOpen".to_owned(),
            serde_json::json!({
                "textDocument": {
                    "uri": uri.as_str(),
                    "languageId": "plaintext",
                    "version": 1,
                    "text": text,
                }
            }),
        ))
    }

    /// Build a `textDocument/didClose` notification for `path`.
    fn did_close_notification(path: &Path) -> Result<lsp_server::Notification> {
        let uri = crate::paths::path_to_lsp_uri(&path.to_string_lossy())?;
        Ok(lsp_server::Notification::new(
            "textDocument/didClose".to_owned(),
            serde_json::json!({ "textDocument": { "uri": uri.as_str() } }),
        ))
    }

    /// Wait until `compiler` has recorded `expected` `workspace/open` calls.
    fn wait_for_opens(
        compiler: &crate::sidecar::fake_compiler::Fake,
        expected: usize,
    ) -> Result<Vec<String>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let opened = compiler.opened(0)?;
            if opened.len() >= expected {
                return Ok(opened);
            }
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {expected} workspace/open calls, got {opened:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A pull-mode diagnostics session wired to `csharp` and `fsharp` fake compilers.
    fn fake_session(
        runtime: &tokio::runtime::Runtime,
    ) -> Result<(
        crate::sidecar::fake_compiler::Fake,
        crate::sidecar::fake_compiler::Fake,
        lsp_server::Connection,
    )> {
        use crate::sidecar::fake_compiler::{empty, Fake};
        use crate::tree_sitter_parse::LangId;

        crate::pull_diagnostics::state::shutdown()?;
        let csharp = Fake::connect_as(runtime, LangId::CSharp, Arc::new(|_, _| empty()));
        let fsharp = Fake::connect_as(runtime, LangId::FSharp, Arc::new(|_, _| empty()));
        let (server, _client) = lsp_server::Connection::memory();
        let capabilities: lsp_types::ClientCapabilities =
            serde_json::from_value(serde_json::json!({"textDocument":{"diagnostic":{}}}))?;
        crate::pull_diagnostics::state::initialize(
            &capabilities,
            &crate::config::DiagnosticsConfig::default(),
            runtime,
            [Some(&csharp.manager), Some(&fsharp.manager)],
            server.sender.clone(),
        )?;
        Ok((csharp, fsharp, server))
    }

    /// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] and [SCRIPT-ROUTE-LAZY].
    #[test]
    fn load_solution_opens_only_matching_or_already_opened_compilers() -> Result<()> {
        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tree(&[
            (
                "CsOnly.slnx",
                "<Solution><Project Path=\"App/App.csproj\" /></Solution>",
            ),
            (
                "FsOnly.slnx",
                "<Solution><Project Path=\"Lib/Lib.fsproj\" /></Solution>",
            ),
        ])?;
        let (csharp, fsharp, server) = fake_session(&runtime)?;
        let sidecars = [Some(&csharp.manager), Some(&fsharp.manager)];
        let vfs = Arc::new(crate::vfs::Vfs::new());

        let csharp_solution = dir
            .path()
            .join("CsOnly.slnx")
            .to_string_lossy()
            .into_owned();
        let req = lsp_server::Request::new(
            1.into(),
            "sharplsp/loadSolution".into(),
            serde_json::json!({"solutionPath": csharp_solution}),
        );
        let _ = crate::solution_load::handle(req, &runtime, sidecars, &server, &vfs)?;
        assert_eq!(wait_for_opens(&csharp, 1)?, [csharp_solution]);
        assert_eq!(
            fsharp.mark()?,
            0,
            "a C#-only solution never wakes an unopened F# compiler"
        );

        let fsharp_solution = dir
            .path()
            .join("FsOnly.slnx")
            .to_string_lossy()
            .into_owned();
        let req = lsp_server::Request::new(
            2.into(),
            "sharplsp/loadSolution".into(),
            serde_json::json!({"solutionPath": fsharp_solution}),
        );
        let _ = crate::solution_load::handle(req, &runtime, sidecars, &server, &vfs)?;
        assert_eq!(
            wait_for_opens(&fsharp, 1)?,
            std::slice::from_ref(&fsharp_solution)
        );
        assert_eq!(
            wait_for_opens(&csharp, 2)?.last(),
            Some(&fsharp_solution),
            "the already-opened C# compiler follows the switch"
        );
        Ok(())
    }

    /// Open and close `file` through the host notification pipeline.
    #[expect(
        clippy::mutable_key_type,
        reason = "lsp_types::Uri Hash/Eq use string repr only"
    )]
    fn open_and_close_document(
        file: &Path,
        text: &str,
        config: &crate::config::SharpLspConfig,
        vfs: &Arc<crate::vfs::Vfs>,
        server: &lsp_server::Connection,
        runtime: &tokio::runtime::Runtime,
        sidecars: [Option<&Arc<crate::sidecar::manager::SidecarManager>>; 2],
    ) -> Result<()> {
        let open = did_open_notification(file, text)?;
        let follow_up =
            crate::workspace_open::OpenFollowUp::new(config, vfs, Some(&server.sender), None);
        crate::notifications::init_workspace_for_file(&open, runtime, sidecars, follow_up);
        let parsers = crate::tree_sitter_parse::TsParsers::new();
        let mut trees = std::collections::HashMap::new();
        let mut ctx = crate::notifications::DocumentContext {
            vfs,
            parsers: &parsers,
            trees: &mut trees,
            connection: server,
            runtime,
            sidecars,
        };
        crate::notifications::handle(open, &mut ctx);
        crate::notifications::handle(did_close_notification(file)?, &mut ctx);
        Ok(())
    }

    /// Implements [SCRIPT-ROUTE-LAZY].
    #[test]
    fn unopened_compilers_stay_idle_until_their_first_did_open() -> Result<()> {
        use crate::config::SharpLspConfig;
        use crate::workspace_open::{start_sidecar, OpenFollowUp, SolutionChoice};

        let runtime = tokio::runtime::Runtime::new()?;
        let dir = tree(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("README.md", "# Notes\n"),
        ])?;
        let (csharp, fsharp, server) = fake_session(&runtime)?;
        let sidecars = [Some(&csharp.manager), Some(&fsharp.manager)];
        let vfs = Arc::new(crate::vfs::Vfs::new());
        let mut config = SharpLspConfig::default();
        let solution = SolutionChoice::new(Some(dir.path()), &config, &server.sender, true);
        let [csharp_eager, fsharp_eager] = solution.eager_targets();
        start_sidecar(
            Some(&csharp.manager),
            csharp_eager,
            OpenFollowUp::new(&config, &vfs, Some(&server.sender), None),
            &runtime,
        );
        start_sidecar(
            Some(&fsharp.manager),
            fsharp_eager,
            OpenFollowUp::new(&config, &vfs, Some(&server.sender), None),
            &runtime,
        );

        open_and_close_document(
            &dir.path().join("README.md"),
            "# Notes\n",
            &config,
            &vfs,
            &server,
            &runtime,
            sidecars,
        )?;
        config.diagnostics.analyzers_enabled = false;
        crate::pull_diagnostics::state::configure(&config.diagnostics)?;
        assert_eq!([csharp.mark()?, fsharp.mark()?], [0, 0]);
        assert!(
            !csharp.manager.workspace_open_requested()
                && !fsharp.manager.workspace_open_requested()
        );

        let script = dir.path().join("build.fsx");
        std::fs::write(&script, "let x = 1\n")?;
        let fsharp_open = did_open_notification(&script, "let x = 1\n")?;
        crate::notifications::init_workspace_for_file(
            &fsharp_open,
            &runtime,
            sidecars,
            OpenFollowUp::new(&config, &vfs, Some(&server.sender), None),
        );
        assert_eq!(
            wait_for_opens(&fsharp, 1)?,
            [script.to_string_lossy().into_owned()]
        );
        assert_eq!(csharp.mark()?, 0, "opening an F# script never wakes Roslyn");

        let app = dir.path().join("App.cs");
        std::fs::write(&app, "System.Console.WriteLine(1);\n")?;
        let csharp_open = did_open_notification(&app, "System.Console.WriteLine(1);\n")?;
        crate::notifications::init_workspace_for_file(
            &csharp_open,
            &runtime,
            sidecars,
            OpenFollowUp::new(&config, &vfs, Some(&server.sender), None),
        );
        assert_eq!(
            wait_for_opens(&csharp, 1)?,
            [app.to_string_lossy().into_owned()]
        );
        Ok(())
    }
}
