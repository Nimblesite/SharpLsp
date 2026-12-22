//! Installs a proof system's checker the first time it is needed: one installer for every
//! system, driven by the pins alone. Implements [VERIFY-INSTALL], [VERIFY-GENERIC-NEUTRAL].
//!
//! Nothing here knows the host's own languages: `catalog`, `claim`, `fetch`, `policy`,
//! `problem` and `unpack` can move into lspkit's verification engine as they are.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::Sender;
use lsp_server::Message;
use lspkit_server::verify::{VerifyContext, paths as engine_paths};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::code_actions::progress::notify;
use crate::config_verify::VerifierId;
use crate::host_state::Host;
use crate::paths;
use crate::signal::Signal;

mod backend;
mod catalog;
mod claim;
mod fetch;
mod job;
mod policy;
mod problem;
mod unpack;

pub use backend::installing;
use catalog::{Catalog, Tool};
use policy::{Facts, Step, decide, offer};

/// How an installation ended: the message, when it did not succeed.
type Outcome = Result<(), String>;

/// The installations of one connection. [SHARPLSP-ARCHITECTURE-STATE]
#[derive(Default)]
pub(crate) struct Installs {
    /// `[verify] install_tools`; off until the configuration was read.
    enabled: Signal<bool>,
    /// Those running, which everyone who needs the same tool waits for.
    running: Signal<BTreeMap<VerifierId, watch::Receiver<Option<Outcome>>>>,
    /// Why a check could not have its tool, since the user last asked for one.
    refused: Signal<BTreeMap<VerifierId, Refusal>>,
}

/// Why a check could not have its tool.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal {
    /// What to tell the user.
    message: String,
    /// Whether they were told.
    told: bool,
}

/// What checking a file still needs before its tools can run.
struct Plan {
    /// The tools `SharpLsp` provides, by system.
    ours: BTreeMap<VerifierId, PathBuf>,
    /// Those of them that are not installed yet.
    missing: Vec<VerifierId>,
    /// The first tool that cannot be provided, and why.
    blocked: Option<(VerifierId, Step)>,
    /// Some tool is one the settings name.
    configured: bool,
}

/// Finds, and where allowed installs, the tools checks need.
pub struct Installer {
    /// The host root, which holds the running installations.
    host: Host,
    /// The editor, which shows progress.
    sender: Sender<Message>,
    /// The pinned tools.
    catalog: Catalog,
    /// The folder they are installed in; `None` without a home folder.
    folder: Option<PathBuf>,
}

impl std::fmt::Debug for Installer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Installer").finish_non_exhaustive()
    }
}

impl Installer {
    /// The installer of the tools this build pins, into the user's own data folder.
    pub fn pinned(host: &Host, sender: &Sender<Message>) -> Arc<Self> {
        Arc::new(Self {
            host: host.clone(),
            sender: sender.clone(),
            catalog: Catalog::pinned(),
            folder: paths::tools_folder(),
        })
    }

    /// Apply `[verify] install_tools`. What was refused may be allowed now.
    pub fn configure(&self, enabled: bool) {
        let _before = self.host.installs.enabled.set(enabled);
        self.forget_refusals();
    }

    /// The user asks for a check: what failed before is tried again.
    pub fn forget_refusals(&self) {
        drop(self.host.installs.refused.set(BTreeMap::new()));
    }

    /// The folder `tool` is installed in, one per pinned file, once it is.
    fn place(&self, system: VerifierId, tool: &Tool) -> Option<PathBuf> {
        let version = tool.folder(&self.catalog.platform)?;
        Some(self.folder.as_ref()?.join(system.name()).join(version))
    }

    /// The executable of `system` that `SharpLsp` installs, there or not.
    fn program(&self, system: VerifierId) -> Option<PathBuf> {
        let tool = self.catalog.tool(system)?;
        Some(self.place(system, tool)?.join(tool.program()))
    }

    /// What is known about the tool of `system`.
    fn facts(&self, ctx: &VerifyContext, system: VerifierId, tool: &Tool) -> Facts {
        let configured = ctx.config.tool_paths.get(system.name());
        let found = engine_paths::find_command(tool.command(), &engine_paths::default_tool_dirs());
        Facts {
            configured: configured.is_some_and(|path| !path.trim().is_empty()),
            found: found.is_some(),
            placed: self.program(system).is_some_and(|file| file.is_file()),
            supported: tool.pin(&self.catalog.platform).is_some(),
            trusted: ctx.config.trusted_workspace,
            enabled: self.host.installs.enabled.get(),
        }
    }

    /// What checking a file with `system` takes.
    fn plan(&self, ctx: &VerifyContext, system: VerifierId) -> Plan {
        let mut plan = Plan {
            ours: BTreeMap::new(),
            missing: Vec::new(),
            blocked: None,
            configured: false,
        };
        for need in self.catalog.needs(system) {
            let Some(tool) = self.catalog.tool(need) else {
                continue;
            };
            let facts = self.facts(ctx, need, tool);
            plan.configured |= facts.configured;
            let step = decide(facts);
            match step {
                Step::Theirs => continue,
                Step::Ours => {}
                Step::Install => plan.missing.push(need),
                Step::Unsupported | Step::Off | Step::Untrusted => {
                    let _first = plan.blocked.get_or_insert((need, step));
                }
            }
            plan.ours
                .extend(self.program(need).map(|program| (need, program)));
        }
        plan
    }

    /// Have the tool of `system`, sharing an installation that is already running.
    async fn have(self: &Arc<Self>, system: VerifierId) -> Outcome {
        let refused = self.host.installs.refused.read(|refused| {
            let refusal = refused.get(&system)?;
            Some(refusal.message.clone())
        });
        if let Some(message) = refused {
            return Err(message);
        }
        let mut ended = self.join(system);
        let outcome = ended.wait_for(Option::is_some).await;
        outcome.map_or_else(
            |_closed| Err(problem::Problem::Stopped.about(self.name(system))),
            |outcome| outcome.clone().unwrap_or(Ok(())),
        )
    }

    /// The running installation of `system`, started when there is none. It runs on its own:
    /// neither an edit nor a cancelled check ends it, only the user does.
    fn join(self: &Arc<Self>, system: VerifierId) -> watch::Receiver<Option<Outcome>> {
        let (ends, ended) = watch::channel(None);
        let shared = self.host.installs.running.update(|running| {
            let live = running.get(&system).filter(|run| run.has_changed().is_ok());
            if let Some(run) = live {
                return Some(run.clone());
            }
            drop(running.insert(system, ended.clone()));
            None
        });
        if let Some(run) = shared {
            return run;
        }
        let this = Arc::clone(self);
        drop(tokio::spawn(async move {
            let outcome = this.install(system).await;
            if let Err(message) = &outcome {
                this.refuse(system, message);
            }
            let running = &this.host.installs.running;
            drop(running.update(|running| running.remove(&system)));
            let _waiting = ends.send(Some(outcome));
        }));
        ended
    }

    /// Remember why a check could not have the tool of `system`. The same reason is told once.
    fn refuse(&self, system: VerifierId, message: &str) {
        self.host.installs.refused.update(|refused| {
            let told = refused
                .get(&system)
                .is_some_and(|known| known.told && known.message == message);
            let message = message.to_owned();
            drop(refused.insert(system, Refusal { message, told }));
        });
    }

    /// Tell the user why checks could not have their tools. `answered` when a command's own
    /// error already did.
    pub fn tell(&self, answered: bool) {
        let untold = self.host.installs.refused.update(|refused| {
            let untold = refused.values_mut().filter(|refusal| !refusal.told);
            let told = untold.map(|refusal| {
                refusal.told = true;
                refusal.message.clone()
            });
            told.collect::<Vec<_>>()
        });
        for message in untold.iter().filter(|_| !answered) {
            let shown = json!({"type": lsp_types::MessageType::WARNING, "message": message});
            notify(&self.sender, "window/showMessage", shown);
        }
    }

    /// Say in `answer`, when it lists the systems, what choosing each one without its tool
    /// leads to ([VERIFY-UI-WIZARD]).
    pub fn describe(&self, ctx: &VerifyContext, mut answer: Value) -> Value {
        let systems = answer.get_mut("verifiers").and_then(Value::as_array_mut);
        for system in systems.into_iter().flatten() {
            let id = serde_json::from_value(system["id"].clone());
            if let (Ok(id), Some(false)) = (id, system["available"].as_bool()) {
                let plan = self.plan(ctx, id);
                if let Some(step) = plan.step() {
                    system["install"] = json!(offer(step));
                }
            }
        }
        answer
    }

    /// The display name of `system`.
    fn name(&self, system: VerifierId) -> &str {
        let tool = self.catalog.tool(system);
        tool.map_or_else(|| system.name(), |tool| &tool.name)
    }

    /// The tool of `system` with its version.
    fn versioned(&self, system: VerifierId) -> String {
        let version = self.catalog.tool(system).map(|tool| tool.version.as_str());
        format!("{} {}", self.name(system), version.unwrap_or_default())
    }

    /// Why no check with `system` can run here when there is no build of `need`.
    fn no_build(&self, system: VerifierId, need: VerifierId) -> String {
        let platform = catalog::in_words(&self.catalog.platform);
        let none = format!("{} has no build for {platform}", self.versioned(need));
        if need == system {
            return none;
        }
        let (this, need) = (self.name(system), self.name(need));
        format!("{this} needs {need}, and {none}")
    }
}

impl Plan {
    /// What stands between the user and a check; `None` when the tools are there.
    fn step(&self) -> Option<Step> {
        let blocked = self.blocked.map(|(_, step)| step);
        blocked.or_else(|| (!self.missing.is_empty()).then_some(Step::Install))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
pub(crate) mod tests;
