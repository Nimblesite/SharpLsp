//! Solution choice and open-failure reporting. Implements
//! [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
use super::*;
use serde_json::json;

#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
#[expect(
    clippy::indexing_slicing,
    reason = "serde_json Value indexing returns Null for absent fields, not a panic"
)]
mod contract {
    use super::*;

    /// A workspace root holding `app/App.sln`.
    fn workspace() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join("app"))?;
        std::fs::write(dir.path().join("app").join("App.sln"), "")?;
        Ok(dir)
    }

    /// The settings layer that sets `csharp.solution_path` to `path`.
    fn choose(path: &str) -> Value {
        json!({"sharplsp":{"csharp":{"solution_path": path}}})
    }

    #[test]
    fn only_a_declared_picker_opts_out_of_the_error() {
        assert!(client_picks_solution(Some(
            &json!({"solutionPicker": true})
        )));
        assert!(!client_picks_solution(Some(
            &json!({"solutionPicker": false})
        )));
        assert!(!client_picks_solution(Some(
            &json!({"solutionPicker": "yes"})
        )));
        assert!(!client_picks_solution(Some(&json!({}))));
        assert!(!client_picks_solution(None));
    }

    #[test]
    fn an_open_failure_is_shown_as_an_error_naming_the_cause() -> Result<()> {
        let (sender, receiver) = crossbeam_channel::unbounded();
        show_open_failure(
            &sender,
            &anyhow::anyhow!("Found 2 solutions (A.sln, B.sln)"),
        );
        let Message::Notification(shown) = receiver.recv()? else {
            anyhow::bail!("expected a notification");
        };
        assert_eq!(shown.method, "window/showMessage");
        assert_eq!(shown.params["type"], 1, "an open failure is an error");
        let message = shown.params["message"].as_str().unwrap_or_default();
        assert!(message.contains("C# workspace"), "{message}");
        assert!(message.contains("A.sln, B.sln"), "{message}");

        drop(receiver);
        show_open_failure(&sender, &anyhow::anyhow!("closed"));
        Ok(())
    }

    #[test]
    fn the_follow_up_scans_only_where_asked_and_enabled() -> Result<()> {
        let vfs = Arc::new(Vfs::new());
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let mut config = SharpLspConfig::default();
        config.diagnostics.project_filter = vec!["App".into()];

        let csharp = OpenFollowUp::new(&config, &vfs, Some(&sender), Some(&sender));
        let (_, filter) = csharp.diagnostics.context("the C# scan runs")?;
        assert_eq!(filter, vec!["App".to_owned()]);
        assert!(csharp.report.is_some());

        let fsharp = OpenFollowUp::new(&config, &vfs, None, None);
        assert!(fsharp.diagnostics.is_none() && fsharp.report.is_none());

        config.diagnostics.solution_wide_analysis = false;
        let off = OpenFollowUp::new(&config, &vfs, Some(&sender), None);
        assert!(off.diagnostics.is_none(), "a disabled scan never runs");
        Ok(())
    }

    #[test]
    fn failures_are_reported_unless_the_client_picks() -> Result<()> {
        let dir = workspace()?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let config = SharpLspConfig::default();

        let shown = SolutionChoice::new(Some(dir.path()), &config, &sender, true);
        assert_eq!(shown.target(), Some(&dir.path().to_path_buf()));
        assert!(shown.report().is_some());

        let picked = SolutionChoice::new(Some(dir.path()), &config, &sender, false);
        assert!(picked.report().is_none());

        let single_file = SolutionChoice::new(None, &config, &sender, true);
        assert!(single_file.target().is_none());
        Ok(())
    }

    #[test]
    fn a_settings_change_moves_the_target_once_per_change() -> Result<()> {
        let dir = workspace()?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let mut configuration = Configuration::new(dir.path().to_path_buf());
        let mut choice =
            SolutionChoice::new(Some(dir.path()), &configuration.config()?, &sender, true);
        assert!(
            choice.moved(&configuration).is_none(),
            "nothing changed yet"
        );

        configuration.update(&choose("app/App.sln"))?;
        let (target, config) = choice.moved(&configuration).context("the solution moved")?;
        assert_eq!(target, dir.path().join("app").join("App.sln"));
        assert_eq!(config.csharp.solution_path, "app/App.sln");
        assert_eq!(choice.target(), Some(&target));
        assert!(
            choice.moved(&configuration).is_none(),
            "the same settings again"
        );

        // A path naming no file falls back to the root, so the root reopens.
        configuration.update(&choose("missing.sln"))?;
        let (target, _) = choice.moved(&configuration).context("back to the root")?;
        assert_eq!(target, dir.path());
        Ok(())
    }

    #[test]
    fn nothing_reopens_without_a_root_or_a_csharp_sidecar() -> Result<()> {
        let dir = workspace()?;
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let mut configuration = Configuration::new(dir.path().to_path_buf());
        configuration.update(&choose("app/App.sln"))?;
        let config = SharpLspConfig::default();

        let mut single_file = SolutionChoice::new(None, &config, &sender, true);
        assert!(single_file.moved(&configuration).is_none());

        let runtime = tokio::runtime::Runtime::new()?;
        let vfs = Arc::new(Vfs::new());
        let mut no_csharp = SolutionChoice::new(Some(dir.path()), &config, &sender, true);
        no_csharp.settings_changed(&configuration, None, &vfs, &runtime);
        assert_eq!(
            no_csharp.target(),
            Some(&dir.path().to_path_buf()),
            "with C# disabled the target stays put"
        );
        Ok(())
    }

    /// Write every `(relative_path, contents)` pair into a fresh workspace folder.
    fn folder_with(files: &[(&str, &str)]) -> Result<tempfile::TempDir> {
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

    /// The `[csharp, fsharp]` eager targets `config` resolves for `root`.
    fn eager_in(root: Option<&Path>, config: &SharpLspConfig) -> [Option<PathBuf>; 2] {
        let (sender, _receiver) = crossbeam_channel::unbounded();
        let choice = SolutionChoice::new(root, config, &sender, true);
        choice.eager_targets().map(Option::<&PathBuf>::cloned)
    }

    /// A classic `.sln` header and `Project(...)` entries for `(type_guid, name, path)`.
    fn classic_sln(entries: &[(&str, &str, &str)]) -> String {
        use std::fmt::Write as _;

        let mut text =
            String::from("\u{feff}Microsoft Visual Studio Solution File, Format Version 12.00\r\n");
        for (index, (kind, name, path)) in entries.iter().enumerate() {
            let id = index + 1;
            let _ = write!(
                text,
                "Project(\"{kind}\") = \"{name}\", \"{path}\", \"{{00000000-0000-0000-0000-{id:012}}}\"\r\nEndProject\r\n"
            );
        }
        text.push_str("Global\r\nEndGlobal\r\n");
        text
    }

    /// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] and [SCRIPT-ROUTE-LAZY].
    #[test]
    fn eager_targets_follow_the_languages_present_in_a_folder() -> Result<()> {
        let default = SharpLspConfig::default();
        assert_eq!(eager_in(None, &default), [None, None]);

        let non_dotnet = folder_with(&[
            ("Cargo.toml", "[package]\nname = \"demo\"\n"),
            ("src/main.rs", "fn main() {}\n"),
            ("package.json", "{}\n"),
            ("web/index.ts", "export const x = 1;\n"),
            ("Directory.Build.props", "<Project />\n"),
            ("bin/Generated.cs", "class Ignored {}\n"),
            ("obj/Generated.fs", "module Ignored\n"),
            ("node_modules/pkg/Tool.csx", "1 + 1\n"),
            (".git/hooks/pre-commit.fsx", "printfn \"hi\"\n"),
        ])?;
        assert_eq!(eager_in(Some(non_dotnet.path()), &default), [None, None]);

        for csharp_file in ["App/App.csproj", "Program.cs", "build.csx", "Counter.razor"] {
            let cs = folder_with(&[(csharp_file, "")])?;
            let root = cs.path().to_path_buf();
            assert_eq!(
                eager_in(Some(&root), &default),
                [Some(root), None],
                "{csharp_file}"
            );
        }

        for fsharp_file in ["Lib/Lib.fsproj", "Lib.fs", "Lib.fsi", "build.fsx"] {
            let fs = folder_with(&[(fsharp_file, "")])?;
            let root = fs.path().to_path_buf();
            assert_eq!(
                eager_in(Some(&root), &default),
                [None, Some(root)],
                "{fsharp_file}"
            );
        }

        let mixed = folder_with(&[("App/App.csproj", ""), ("Lib/Lib.fsproj", "")])?;
        let mixed_root = mixed.path().to_path_buf();
        assert_eq!(
            eager_in(Some(&mixed_root), &default),
            [Some(mixed_root.clone()), Some(mixed_root)]
        );
        Ok(())
    }

    /// Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] and [SCRIPT-ROUTE-LAZY].
    #[test]
    fn eager_targets_follow_the_projects_a_solution_lists() -> Result<()> {
        let default = SharpLspConfig::default();
        let cs_sln = classic_sln(&[
            ("{2150E333-8FDC-42A3-9474-1A3956D46DE8}", "src", "src"),
            (
                "{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}",
                "Core, Api",
                "src\\Core\\Core.csproj",
            ),
        ]);
        let fs_slnx = "<Solution>\n  <Folder Name=\"/src/\">\n    <Project Path=\"src/Lib/Lib.fsproj\" />\n  </Folder>\n</Solution>\n";
        let cpp_sln = classic_sln(&[(
            "{8BC9CEB8-8B4A-11D0-8D11-00A0C91BC942}",
            "Engine",
            "Engine\\Engine.vcxproj",
        )]);

        // External projects referenced from a solution in an otherwise empty workspace root.
        let external_fs = folder_with(&[("All.slnx", fs_slnx)])?;
        let fs_root = external_fs.path().to_path_buf();
        assert_eq!(eager_in(Some(&fs_root), &default), [None, Some(fs_root)]);

        let cpp = folder_with(&[("Engine.sln", &cpp_sln), ("Engine/main.cpp", "")])?;
        assert_eq!(eager_in(Some(cpp.path()), &default), [None, None]);

        // In a mixed repo, `csharp.solution_path` scopes both compilers to the chosen solution.
        let monorepo = folder_with(&[
            ("cs/CsOnly.sln", &cs_sln),
            ("cs/src/Core/Core.csproj", "<Project />"),
            ("fs/FsOnly.slnx", fs_slnx),
            ("fs/src/Lib/Lib.fsproj", "<Project />"),
            (
                "Both.slnx",
                "<Solution><Project Path=\"cs/src/Core/Core.csproj\" /><Project Path=\"fs/src/Lib/Lib.fsproj\" /></Solution>",
            ),
        ])?;
        let mut config = SharpLspConfig::default();
        config.csharp.solution_path = "cs/CsOnly.sln".to_owned();
        let csharp_choice = monorepo.path().join("cs/CsOnly.sln");
        assert_eq!(
            eager_in(Some(monorepo.path()), &config),
            [Some(csharp_choice), None]
        );

        config.csharp.solution_path = "fs/FsOnly.slnx".to_owned();
        let fsharp_choice = monorepo.path().join("fs/FsOnly.slnx");
        assert_eq!(
            eager_in(Some(monorepo.path()), &config),
            [None, Some(fsharp_choice)]
        );

        config.csharp.solution_path = "Both.slnx".to_owned();
        let chosen_both = monorepo.path().join("Both.slnx");
        assert_eq!(
            eager_in(Some(monorepo.path()), &config),
            [Some(chosen_both.clone()), Some(chosen_both)]
        );
        Ok(())
    }
}
