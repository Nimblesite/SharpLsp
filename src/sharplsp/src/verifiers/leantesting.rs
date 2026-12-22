//! `LeanTesting`: Lean 4 theorems tied to C# and F# source. The `leantesting` tool says
//! whether the code still is what the theorems speak about, Lean says whether they hold,
//! and a law is `Proved` only when both do. Implements [VERIFY-ADAPTERS-LEANTESTING].

use std::path::{Path, PathBuf};
use std::time::Instant;

use async_trait::async_trait;
use lspkit_server::verify::adapters::{ToolVerifierSpec, probe_tool_verifier_info};
use lspkit_server::verify::wire::{
    VerificationFileReport, VerifierCapabilities, VerifierInfo, VerifyFileParams,
};
use lspkit_server::verify::{VerifierBackend, VerifyContext, VerifyError, paths as engine_paths};

use super::{require_trust, saved_text};
use crate::config_verify::VerifierId;
use crate::paths;

mod kernel;
pub mod origin;
pub mod project;
mod report;
mod tool;

/// This system.
const SYSTEM: VerifierId = VerifierId::LeanTesting;

/// How to get Lean, which checks the theorems.
const LEAN_HINT: &str = "https://lean-lang.org/install/";

/// What the UI says about this system.
const SPEC: ToolVerifierSpec = ToolVerifierSpec {
    id: SYSTEM.name(),
    display_name: "LeanTesting",
    summary: "Links C# and F# methods to Lean 4 theorems and reports when either side changes.",
    extensions: &[],
    manifest_files: &[project::SETTINGS_FILE],
    binary: "leantesting",
    install_hint: "dotnet tool install -g Soltes.LeanTesting.Tool",
    homepage: "https://github.com/wieslawsoltes/LeanTesting",
    version_args: &[],
    env: &[],
};

/// The `LeanTesting` adapter.
#[derive(Debug)]
pub struct LeanTestingBackend;

#[async_trait]
impl VerifierBackend for LeanTestingBackend {
    fn id(&self) -> &'static str {
        SPEC.id
    }

    async fn info(&self, ctx: &VerifyContext) -> VerifierInfo {
        let capabilities = VerifierCapabilities {
            batch_check: true,
            counterexamples: false,
            code_generation: false,
            code_bridge: true,
            axiom_audit: true,
        };
        // The tool prints no version, only its help.
        let mut info = probe_tool_verifier_info(ctx, &SPEC, capabilities).await;
        info.version = None;
        if info.available && resolve_lake(ctx).is_err() {
            info.available = false;
            LEAN_HINT.clone_into(&mut info.install_hint);
        }
        info
    }

    fn handles_file(&self, file_path: &Path) -> bool {
        paths::has_file_name(file_path, project::SETTINGS_FILE)
    }

    async fn verify_file(
        &self,
        ctx: &VerifyContext,
        params: &VerifyFileParams,
    ) -> Result<VerificationFileReport, VerifyError> {
        let started = Instant::now();
        let file = engine_paths::resolve_normalized(
            Path::new(&params.file_path),
            ctx.workspace_root.as_deref(),
        );
        require_trust(ctx, "building the project's Lean proofs")?;
        let program = ctx.resolve_tool(SPEC.id, SPEC.id, SPEC.binary, SPEC.install_hint)?;
        let lake = resolve_lake(ctx)?;
        let text = saved_text(&file, params)?;
        let project = project::Project::load(&file, &text)
            .map_err(|error| VerifyError::Other(format!("{error:#}")))?;
        let timeout = ctx.effective_timeout_secs(params.timeout_secs);
        let mut checks = tool::check(&program, &file, timeout).await?;
        // Without an inventory every source is listed as changed, though none was reviewed.
        checks.stale.retain(|_| project.reviewed);
        let lake = kernel::Lake {
            program: &lake,
            directory: &project.lean_directory,
            timeout,
        };
        let proofs = lake.check(&project.laws).await?;
        let mut report = report::build(&file, &project, &checks, &proofs);
        report.duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        Ok(report)
    }
}

/// Whether `edited` is one of the files that make up the project `proof` marks: a Lean
/// source beneath it, its laws, its contracts or its inventory.
pub fn shares_project(proof: &Path, edited: &Path) -> bool {
    if !paths::has_file_name(proof, project::SETTINGS_FILE) {
        return false;
    }
    let Some(root) = paths::directory_of(proof) else {
        return false;
    };
    if paths::has_extension(edited, &["lean"]) {
        return paths::relative_to(edited, &root)
            .is_some_and(|file| !paths::slashed(&file).contains(".lake/"));
    }
    paths::has_extension(edited, &["json"])
        && project::read_settings(proof).is_ok_and(|settings| {
            [
                settings.laws_manifest,
                settings.contracts,
                settings.inventory,
            ]
            .iter()
            .map(|file| paths::resolve_against(file, Some(&root)))
            .any(|file| paths::same_native_path(&file, edited))
        })
}

/// `lake`, which ships beside the `lean` the user configured, or is on `PATH`.
fn resolve_lake(ctx: &VerifyContext) -> Result<PathBuf, VerifyError> {
    let lean = VerifierId::Lean.name();
    let configured = ctx.config.tool_paths.get(lean);
    if configured.is_none_or(|path| path.trim().is_empty()) {
        return ctx.resolve_tool(SPEC.id, "", "lake", LEAN_HINT);
    }
    let lean = ctx.resolve_tool(SPEC.id, lean, "lean", LEAN_HINT)?;
    let beside = paths::directory_of(&lean).map(|dir| dir.join(paths::executable_name("lake")));
    beside
        .filter(|lake| lake.is_file())
        .ok_or_else(|| VerifyError::ToolMissing {
            verifier: SPEC.id.to_owned(),
            binary: "lake".to_owned(),
            install_hint: LEAN_HINT.to_owned(),
        })
}
