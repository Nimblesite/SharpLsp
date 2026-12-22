//! Puts the installer in front of every system's backend, so whatever asks for a check, one
//! file, all files, a save or the wizard, gets its tool the same way.
//! Implements [VERIFY-INSTALL].

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use lspkit_server::verify::wire::{
    GenerateTestsParams, GeneratedArtifactReport, VerificationFileReport, VerifierInfo,
    VerifyFileParams,
};
use lspkit_server::verify::{VerifierBackend, VerifyContext, VerifyError, paths as engine_paths};

use super::policy::Step;
use super::{Installer, Plan};
use crate::config_verify::VerifierId;
use crate::verifiers::{backends, runs_workspace_code};

/// Every system's backend, each with `installer` in front.
pub fn installing(installer: &Arc<Installer>) -> Vec<Arc<dyn VerifierBackend>> {
    let front = |(system, inner)| -> Arc<dyn VerifierBackend> {
        Arc::new(Installing {
            system,
            inner,
            installer: Arc::clone(installer),
        })
    };
    backends().into_iter().map(front).collect()
}

/// A backend that installs its tool when it is needed and missing.
#[derive(Debug)]
struct Installing {
    /// The system.
    system: VerifierId,
    /// Its own backend.
    inner: Arc<dyn VerifierBackend>,
    /// What provides its tools.
    installer: Arc<Installer>,
}

#[async_trait]
impl VerifierBackend for Installing {
    fn id(&self) -> &'static str {
        self.inner.id()
    }

    async fn info(&self, ctx: &VerifyContext) -> VerifierInfo {
        let plan = self.installer.plan(ctx, self.system);
        let mut info = self.inner.info(&plan.context(ctx, true)).await;
        // The plan decides for every tool a check runs; a backend may know only its own.
        info.available &= plan.blocked.is_none();
        if !info.available {
            info.install_hint = self.hint(&plan, &info);
        }
        info
    }

    fn handles_file(&self, file: &Path) -> bool {
        self.inner.handles_file(file)
    }

    async fn verify_file(
        &self,
        ctx: &VerifyContext,
        params: &VerifyFileParams,
    ) -> Result<VerificationFileReport, VerifyError> {
        let plan = self.ready(ctx).await?;
        let file = Path::new(&params.file_path);
        let file = engine_paths::resolve_normalized(file, ctx.workspace_root.as_deref());
        let harmless = !runs_workspace_code(self.system, &file);
        let ctx = plan.context(ctx, harmless);
        let checked = self.inner.verify_file(&ctx, params).await;
        checked.map_err(|error| self.noted(error))
    }

    async fn generate_tests(
        &self,
        ctx: &VerifyContext,
        params: &GenerateTestsParams,
    ) -> Result<GeneratedArtifactReport, VerifyError> {
        let plan = self.ready(ctx).await?;
        let ctx = plan.context(ctx, false);
        let made = self.inner.generate_tests(&ctx, params).await;
        made.map_err(|error| self.noted(error))
    }
}

impl Installing {
    /// Provide every tool this system needs, or say why that cannot be.
    async fn ready(&self, ctx: &VerifyContext) -> Result<Plan, VerifyError> {
        let plan = self.installer.plan(ctx, self.system);
        if let Some((need, step)) = plan.blocked {
            let refusal = self.refusal(ctx, need, step).await;
            self.installer.refuse(self.system, &refusal.to_string());
            return Err(refusal);
        }
        for need in &plan.missing {
            let had = self.installer.have(*need).await;
            had.map_err(VerifyError::Other)?;
        }
        Ok(plan)
    }

    /// `error`, remembered when it says that the user's own tool is not there: Verify All and
    /// saves report no error of their own.
    fn noted(&self, error: VerifyError) -> VerifyError {
        let VerifyError::ToolMissing {
            verifier, binary, ..
        } = error
        else {
            return error;
        };
        let error = VerifyError::ToolMissing {
            verifier,
            binary,
            install_hint: format!("correct or clear verify.paths.{}", self.system.name()),
        };
        self.installer.refuse(self.system, &error.to_string());
        error
    }

    /// Why a check cannot have the tool of `need`.
    async fn refusal(&self, ctx: &VerifyContext, need: VerifierId, step: Step) -> VerifyError {
        let (installer, system) = (&self.installer, self.system);
        match step {
            Step::Untrusted => {
                VerifyError::UntrustedWorkspace(format!("installing {}", installer.name(need)))
            }
            Step::Unsupported => {
                VerifyError::Other(format!("{}.", installer.no_build(system, need)))
            }
            Step::Off | Step::Install | Step::Ours | Step::Theirs => {
                let home = self.inner.info(ctx).await.homepage;
                VerifyError::ToolMissing {
                    verifier: installer.name(self.system).to_owned(),
                    binary: installer.name(need).to_owned(),
                    install_hint: format!("{home}, or turn on verify.install_tools"),
                }
            }
        }
    }

    /// What the UI says about how the missing tool gets here.
    fn hint(&self, plan: &Plan, info: &VerifierInfo) -> String {
        let installer = &self.installer;
        match plan.blocked {
            Some((need, Step::Unsupported)) => installer.no_build(self.system, need),
            Some(_) => info.homepage.clone(),
            None if plan.missing.is_empty() => info.homepage.clone(),
            None => {
                let names = plan.missing.iter().map(|need| installer.versioned(*need));
                let names = names.collect::<Vec<_>>().join(" and ");
                format!("SharpLsp installs {names} when it is first needed")
            }
        }
    }
}

impl Plan {
    /// `ctx` with the tools `SharpLsp` provides. In an untrusted workspace they may still
    /// check a file, as a tool on `PATH` may, when that is `harmless`: they are not the
    /// workspace's choice.
    fn context(&self, ctx: &VerifyContext, harmless: bool) -> VerifyContext {
        let mut ready = ctx.clone();
        let ours = self.ours.iter();
        let ours =
            ours.map(|(id, path)| (id.name().to_owned(), engine_paths::normalize_string(path)));
        ready.config.tool_paths.extend(ours);
        ready.config.trusted_workspace |= harmless && !self.configured && !self.ours.is_empty();
        ready
    }
}
