//! Configuration system for `SharpLsp`.
//!
//! Loads settings from `sharplsp.toml` found by walking up from the workspace root.
//! Falls back to sensible defaults when no config file is present.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// Top-level configuration loaded from `sharplsp.toml`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SharpLspConfig {
    /// Editor-independent test build settings. Implements [TEST-BUILD-CONFIGURATION].
    pub testing: TestingConfig,
    /// Editor-independent debugger policy.
    pub debug: crate::config_debug::DebugConfig,
    /// General server settings.
    pub server: ServerConfig,
    /// C# sidecar configuration.
    pub csharp: CSharpConfig,
    /// F# sidecar configuration.
    pub fsharp: FSharpConfig,
    /// Diagnostics settings.
    pub diagnostics: DiagnosticsConfig,
    /// Static analyzer settings (dead-code, monorepo gating).
    pub analyzers: AnalyzersConfig,
    /// Profiler settings.
    pub profiler: ProfilerConfig,
    /// `NuGet` package-maintenance settings. Implements [PKG-VULN-SEVERITY].
    pub nuget: crate::config_nuget::NuGetConfig,
    /// Generic `#line`-mapped template `AdditionalFiles` settings (#619).
    pub templates: crate::templates::TemplatesConfig,
    /// Formal verification settings. Implements [VERIFY-CONFIG].
    pub verify: crate::config_verify::VerifyConfig,
}

/// Configuration shared by test discovery, execution and debugging.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TestingConfig {
    /// `MSBuild` configuration, explicitly Debug unless the user overrides it.
    pub configuration: String,
}

impl Default for TestingConfig {
    fn default() -> Self {
        Self {
            configuration: "Debug".to_owned(),
        }
    }
}

/// Server-level settings.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// Log level filter (e.g. "info", "debug", "trace").
    pub log_level: String,
    /// Debounce window in milliseconds for semantic requests.
    pub debounce_ms: u64,
}

/// C# sidecar configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CSharpConfig {
    /// Whether C# support is enabled.
    pub enabled: bool,
    /// Path to the solution file. Auto-detected if empty.
    pub solution_path: String,
}

/// F# sidecar configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FSharpConfig {
    /// Whether F# support is enabled.
    pub enabled: bool,
    /// Extra compiler arguments every script is checked with, as `dotnet fsi`
    /// would be started with them: `--define:`, `--langversion:`, `--nowarn:`.
    /// Implements [SCRIPT-FSX-ARGUMENTS].
    pub script_arguments: Vec<String>,
}

/// Diagnostics configuration.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiagnosticsConfig {
    /// Whether to run Roslyn analyzers.
    pub analyzers_enabled: bool,
    /// Whether to run solution-wide analysis.
    pub solution_wide_analysis: bool,
    /// Project name patterns to include (empty = all projects).
    pub project_filter: Vec<String>,
    /// Drop diagnostics below this severity. Implements [DIAG-CONFIG].
    pub min_severity: MinimumDiagnosticSeverity,
    /// Maximum diagnostics per file after filtering; zero is unlimited. [DIAG-CONFIG]
    pub max_per_file: usize,
    /// Coalesce diagnostic refreshes for this many milliseconds. [DIAG-LSP-REFRESH]
    pub refresh_debounce_ms: u64,
    /// Restore stale project assets before explicitly opening a workspace. [DIAG-RESTORE]
    pub auto_restore_on_open: bool,
}

/// Validated diagnostic severity threshold. Implements [DIAG-CONFIG].
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MinimumDiagnosticSeverity {
    /// Compiler or analyzer errors only.
    Error,
    /// Errors and warnings.
    Warning,
    /// Errors, warnings and informational diagnostics.
    Info,
    /// Include hints as well.
    #[default]
    Hint,
}

impl MinimumDiagnosticSeverity {
    /// The threshold uses the protocol's existing severity ordering.
    pub fn lsp(self) -> lsp_types::DiagnosticSeverity {
        match self {
            Self::Error => lsp_types::DiagnosticSeverity::ERROR,
            Self::Warning => lsp_types::DiagnosticSeverity::WARNING,
            Self::Info => lsp_types::DiagnosticSeverity::INFORMATION,
            Self::Hint => lsp_types::DiagnosticSeverity::HINT,
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            log_level: "info".to_string(),
            debounce_ms: 150,
        }
    }
}

impl Default for CSharpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            solution_path: String::new(),
        }
    }
}

impl CSharpConfig {
    /// The path to hand the C# sidecar's `workspace/open`.
    ///
    /// A workspace root holding more than one `.sln`/`.slnx` is ambiguous, and
    /// the sidecar's recursive discovery deliberately refuses to guess — it
    /// returns no target, and the whole solution fails to load. `solution_path`
    /// is how the user resolves that: it names the solution to open, absolute
    /// or relative to the workspace root.
    ///
    /// Falls back to the root — restoring plain auto-discovery — when unset, or
    /// when the configured path names no existing file. Implements
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
    pub fn open_target(&self, workspace_root: &Path) -> PathBuf {
        let configured = self.solution_path.trim();
        if configured.is_empty() {
            return workspace_root.to_path_buf();
        }

        let candidate = Path::new(configured);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            workspace_root.join(candidate)
        };

        if resolved.is_file() {
            info!("Opening configured solution {}", resolved.display());
            return resolved;
        }

        warn!(
            "csharp.solution_path `{configured}` does not name an existing file ({}); \
             falling back to workspace-root discovery",
            resolved.display()
        );
        workspace_root.to_path_buf()
    }

    /// `open_target`, preferring the solution the editor `remembered` to a root
    /// that may hold several: settings naming none never unseat it. [DIAG-LSP-REFRESH]
    pub fn open_target_or(&self, root: &Path, remembered: Option<&Path>) -> PathBuf {
        let configured = self.open_target(root);
        let named = configured != root;
        remembered
            .filter(|_| !named)
            .map_or(configured, Path::to_path_buf)
    }
}

impl Default for FSharpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            script_arguments: Vec::new(),
        }
    }
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            analyzers_enabled: true,
            solution_wide_analysis: true,
            project_filter: Vec::new(),
            min_severity: MinimumDiagnosticSeverity::default(),
            max_per_file: 0,
            refresh_debounce_ms: 2_000,
            auto_restore_on_open: true,
        }
    }
}

/// Static-analyzer configuration. Drives the novel monorepo dead-code analyzer
/// implemented in both the F# (FCS) and C# (Roslyn) sidecars.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnalyzersConfig {
    /// Whether the dead-code analyzer runs at all.
    pub dead_code: bool,
    /// When `true`, the workspace is the entire world: a public symbol with no
    /// uses anywhere is genuinely dead and is reported as an **error**. When
    /// `false`, public symbols are assumed to be an external API and only
    /// private/internal dead code is reported (as a warning).
    pub monorepo: bool,
}

impl Default for AnalyzersConfig {
    fn default() -> Self {
        Self {
            dead_code: true,
            monorepo: false,
        }
    }
}

/// Profiler configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfilerConfig {
    /// Maximum concurrent profiling sessions (CPU and memory together).
    pub max_concurrent_sessions: u32,
    /// Output directory for profile artifacts, relative to the workspace root.
    pub output_directory: String,
}

impl Default for ProfilerConfig {
    fn default() -> Self {
        Self {
            max_concurrent_sessions: 5,
            output_directory: ".sharplsp/profiles".to_string(),
        }
    }
}

/// The config file name we search for.
pub(crate) const CONFIG_FILE_NAME: &str = "sharplsp.toml";

/// Load configuration by searching for `sharplsp.toml` starting from `workspace_root`
/// and walking up to parent directories, with the editor's `client` settings layered
/// on top. Returns defaults if no file is found.
pub fn load_config(workspace_root: &Path, client: &serde_json::Value) -> Result<SharpLspConfig> {
    let value = crate::configuration::resolve(
        workspace_root,
        crate::configuration::user_config_file().as_deref(),
        client,
        serde_json::json!({}),
    )?;
    Ok(serde_json::from_value(value)?)
}

/// Walk up from `start` looking for `sharplsp.toml`, through lspkit's layered config.
pub(crate) fn find_config_file(start: &Path) -> Option<PathBuf> {
    lspkit::config::find_ancestor(start, CONFIG_FILE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_default_config() {
        let config = SharpLspConfig::default();
        assert_eq!(config.server.log_level, "info");
        assert_eq!(config.server.debounce_ms, 150);
        assert!(config.csharp.enabled);
        assert!(config.fsharp.enabled);
        assert!(config.diagnostics.analyzers_enabled);
        assert!(config.diagnostics.solution_wide_analysis);
        assert!(
            matches!(config.diagnostics.project_filter.as_slice(), []),
            "{:?}",
            config.diagnostics.project_filter
        );
        assert!(config.analyzers.dead_code);
        assert!(!config.analyzers.monorepo);
        assert_eq!(config.profiler.max_concurrent_sessions, 5);
        assert_eq!(config.profiler.output_directory, ".sharplsp/profiles");
        assert_eq!(
            config.nuget.vulnerabilities.high,
            crate::config_nuget::MappedSeverity::Error
        );
    }

    #[test]
    fn test_parse_minimal_toml() {
        let toml_str = "";
        let config: SharpLspConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.server.debounce_ms, 150);
    }

    #[test]
    fn test_parse_partial_toml() {
        let toml_str = r#"
[server]
log_level = "debug"
debounce_ms = 200

[csharp]
solution_path = "MyApp.sln"

[diagnostics]
solution_wide_analysis = true
project_filter = ["MyApp.Core", "MyApp.Api"]
"#;
        let config: SharpLspConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.server.log_level, "debug");
        assert_eq!(config.server.debounce_ms, 200);
        assert_eq!(config.csharp.solution_path, "MyApp.sln");
        assert!(config.diagnostics.solution_wide_analysis);
        assert_eq!(
            config.diagnostics.project_filter,
            vec!["MyApp.Core", "MyApp.Api"]
        );
        // Defaults still apply for unset fields
        assert!(config.fsharp.enabled);
    }

    /// A configured `solution_path` must be the path opened, not the workspace
    /// root. Sending the root leaves the sidecar to rediscover, and in a root
    /// holding several solutions that discovery is ambiguous and loads nothing —
    /// no hover, no completions, no diagnostics. Implements
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
    #[test]
    fn test_relative_solution_path_is_opened_not_workspace_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let app = root.join("app");
        fs::create_dir_all(&app).unwrap();
        let sln = app.join("App.sln");
        fs::write(&sln, "").unwrap();
        // A second solution elsewhere is what makes discovery ambiguous.
        fs::create_dir_all(root.join("other")).unwrap();
        fs::write(root.join("other").join("Other.sln"), "").unwrap();

        let config = CSharpConfig {
            enabled: true,
            solution_path: "app/App.sln".to_string(),
        };

        assert_eq!(config.open_target(root), sln);
    }

    #[test]
    fn test_absolute_solution_path_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sln = root.join("Explicit.sln");
        fs::write(&sln, "").unwrap();

        let config = CSharpConfig {
            enabled: true,
            solution_path: sln.to_string_lossy().to_string(),
        };

        assert_eq!(config.open_target(root), sln);
    }

    /// An empty `solution_path` is unset; a stale or misspelled one must not
    /// wedge the sidecar on a path that does not exist; a directory is not a
    /// solution. Each falls back to the workspace root and its auto-discovery.
    #[test]
    fn test_unusable_solution_path_falls_back_to_workspace_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("app")).unwrap();

        for solution_path in ["", "does/not/exist.sln", "app"] {
            let config = CSharpConfig {
                enabled: true,
                solution_path: solution_path.to_string(),
            };
            assert_eq!(config.open_target(root), root, "{solution_path:?}");
        }
        assert_eq!(CSharpConfig::default().open_target(root), root);
    }

    /// An unknown key is rejected in every section, never silently ignored.
    #[test]
    fn test_unknown_fields_rejected() {
        for toml_str in [
            "[server]\nnonexistent_field = true\n",
            "[analyzers]\nbogus = true\n",
        ] {
            let result: std::result::Result<SharpLspConfig, _> = toml::from_str(toml_str);
            assert!(result.is_err(), "{toml_str}");
        }
    }

    /// `[analyzers]` with both flags, with only `monorepo` (`dead_code` keeps
    /// its default of true), and absent altogether.
    #[test]
    fn test_parse_analyzers_section() {
        for (toml_str, dead_code, monorepo) in [
            (
                "[analyzers]\ndead_code = true\nmonorepo = true\n",
                true,
                true,
            ),
            ("[analyzers]\nmonorepo = true\n", true, true),
            ("", true, false),
        ] {
            let config: SharpLspConfig = toml::from_str(toml_str).unwrap();
            assert_eq!(config.analyzers.dead_code, dead_code, "{toml_str}");
            assert_eq!(config.analyzers.monorepo, monorepo, "{toml_str}");
        }
    }

    #[test]
    fn test_find_config_file_in_directory() {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("sharplsp.toml");
        fs::write(&config_path, "[server]\nlog_level = \"trace\"\n").unwrap();

        let found = find_config_file(temp.path());
        assert_eq!(found, Some(config_path));
    }

    #[test]
    fn test_find_config_file_walks_up() {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("sharplsp.toml");
        fs::write(&config_path, "").unwrap();

        let subdir = temp.path().join("src").join("deep");
        fs::create_dir_all(&subdir).unwrap();

        let found = find_config_file(&subdir);
        assert_eq!(found, Some(config_path));
    }

    #[test]
    fn test_find_config_file_none() {
        let temp = tempfile::tempdir().unwrap();
        let found = find_config_file(temp.path());
        assert!(found.is_none());
    }

    #[test]
    fn test_load_config_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let config = load_config(temp.path(), &serde_json::json!({})).unwrap();
        assert_eq!(config.server.log_level, "info");
    }

    #[test]
    fn test_load_config_from_file() {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("sharplsp.toml");
        fs::write(
            &config_path,
            r#"
[server]
log_level = "warn"
debounce_ms = 300

[fsharp]
enabled = false
"#,
        )
        .unwrap();

        let config = load_config(temp.path(), &serde_json::json!({})).unwrap();
        assert_eq!(config.server.log_level, "warn");
        assert_eq!(config.server.debounce_ms, 300);
        assert!(!config.fsharp.enabled);
        assert!(config.csharp.enabled);
    }
}
