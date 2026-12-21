//! Opening a workspace in a sidecar, choosing the solution the C# sidecar
//! opens, and telling the user when it cannot open one. Implements
//! [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH].
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::{Context, Result};
use crossbeam_channel::Sender;
use lsp_server::{Message, Notification};
use lsp_types::notification::{Notification as _, ShowMessage};
use lsp_types::{MessageType, ShowMessageParams};
use serde_json::Value;
use tracing::{debug, error, info, warn};

use crate::config::{AnalyzersConfig, SharpLspConfig};
use crate::configuration::Configuration;
use crate::diagnostics;
use crate::host_state::Host;
use crate::paths::native_paths_equal;
use crate::pull_diagnostics::state;
use crate::sidecar::manager::{SidecarManager, WorkspaceOpenTicket};
use crate::templates::Templates;
use crate::workspace_targets::{languages_of, solution_languages};

/// Follow-up work after `workspace/open`: analyzers, scan target and failure sink.
pub(crate) struct OpenFollowUp {
    /// Pushed to the sidecar once the workspace opens.
    analyzers: AnalyzersConfig,
    /// Solution-wide diagnostics sink and project filter (`None` when off).
    diagnostics: Option<(Sender<Message>, Vec<String>)>,
    /// Open-failure report channel (`None` when suppressed).
    report: Option<Sender<Message>>,
}

impl OpenFollowUp {
    /// Build follow-up actions from `config`.
    pub(crate) fn new(
        config: &SharpLspConfig,
        scan: Option<&Sender<Message>>,
        report: Option<&Sender<Message>>,
    ) -> Self {
        let diagnostics = scan
            .filter(|_| config.diagnostics.solution_wide_analysis)
            .map(|sender| (sender.clone(), config.diagnostics.project_filter.clone()));
        Self {
            analyzers: config.analyzers.clone(),
            diagnostics,
            report: report.cloned(),
        }
    }
}

/// Open `target` in a sidecar, then monitor its health after `workspace/open` finishes.
pub(crate) fn start_sidecar(
    sidecar: Option<&Arc<SidecarManager>>,
    target: Option<&PathBuf>,
    follow_up: OpenFollowUp,
    runtime: &tokio::runtime::Runtime,
) {
    if let (Some(sidecar), Some(target)) = (sidecar, target) {
        let target = target.to_string_lossy().to_string();
        let host = sidecar.host();
        let generation = selection_generation(host, &target);
        let ticket = sidecar.begin_workspace_open(generation);
        let sidecar = Arc::clone(sidecar);
        crate::explorer_cache::announce(sidecar.host(), &target);
        drop(runtime.spawn(async move {
            if open_and_follow_up(&sidecar, &target, generation, ticket, follow_up).await {
                watch(sidecar).await;
            }
        }));
    }
}

/// The selection generation an open of `target` must still match when it finishes.
/// Non-selection opens (folder or single file) are never superseded. [PERF-PROGRESSIVE-LOAD]
fn selection_generation(host: &Host, target: &str) -> Option<u64> {
    let selected = state::workspace(host).ok().flatten()?;
    native_paths_equal(&selected, target)
        .then(|| state::workspace_generation(host).ok())
        .flatten()
}

/// After a successful open: warm the compiler and monitor its health. Each
/// runs at most once per sidecar, so every successful open asks for both.
pub(crate) async fn watch(sidecar: Arc<SidecarManager>) {
    drop(tokio::spawn(Arc::clone(&sidecar).start_warm_up()));
    sidecar.start_health_monitor().await;
}

/// Open `target`, then configure analyzers and start the diagnostics scan.
async fn open_and_follow_up(
    sidecar: &Arc<SidecarManager>,
    target: &str,
    generation: Option<u64>,
    mut ticket: WorkspaceOpenTicket,
    follow_up: OpenFollowUp,
) -> bool {
    // The explorer's tree is read before the compiler takes the load. [PERF-PROGRESSIVE-LOAD]
    crate::explorer_cache::prefetch(sidecar, target).await;
    let host = sidecar.host();
    let opened = open_workspace_if_current(sidecar, target, generation, 0).await;
    ticket.release();
    if matches!(opened, Ok(false))
        || !generation.is_none_or(|held| state::is_current_workspace(host, held))
    {
        return false;
    }
    sidecar.mark_workspace_open_finished();
    if let Err(err) = opened {
        error!("Failed to open workspace in sidecar: {err:#}");
        if let Some(sender) = &follow_up.report {
            show_open_failure(sender, &err);
        }
        return false;
    }
    // The open applied the live diagnostic policy before loading. [DIAG-RESTORE]
    configure_analyzers(sidecar, &follow_up.analyzers).await;
    if state::is_pull(host) {
        state::engine_changed(host);
        return true;
    }
    if let Some((sender, project_filter)) = follow_up.diagnostics {
        debug!("Starting solution-wide diagnostics scan");
        diagnostics::request_solution_in_background(Arc::clone(sidecar), sender, project_filter);
    }
    true
}

/// The workspace a sidecar last opened ([DIAG-LSP-REFRESH],
/// [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]).
#[derive(Default)]
pub(crate) struct OpenedWorkspace {
    /// The solution, project, folder or file the last open sent.
    pub(crate) target: Option<String>,
    /// When the last open began ([DIAG-LSP-REFRESH]).
    pub(crate) started: Option<SystemTime>,
    /// Project and config files read, by content hash ([DIAG-LSP-REFRESH]).
    pub(crate) read: std::collections::HashMap<String, (PathBuf, u64)>,
    /// Project and solution files under a folder target at open (#694).
    pub(crate) folder_projects: Option<std::collections::BTreeMap<String, PathBuf>>,
    /// When the last open completed ([DIAG-RESTORE]).
    pub(crate) settled: Option<SystemTime>,
    /// Workspace-selection generation at which this open completed.
    pub(crate) generation: Option<u64>,
    /// Whether `auto_restore_on_open` was enabled when this workspace opened.
    pub(crate) auto_restore: Option<bool>,
}

/// Open the workspace in a sidecar, serialized against every other open of
/// this sidecar so the last one always wins ([DIAG-LSP-REFRESH], #494).
#[cfg(test)]
pub(crate) async fn open_workspace(sidecar: &SidecarManager, root: &str) -> Result<()> {
    open_workspace_if_current(sidecar, root, None, 0)
        .await
        .map(|_| ())
}

/// Check the generation while holding the workspace lock, since another open
/// may have won it while this one was still reading ahead. [PERF-PROGRESSIVE-LOAD]
pub(crate) async fn open_workspace_if_current(
    sidecar: &SidecarManager,
    root: &str,
    generation: Option<u64>,
    load_id: u64,
) -> Result<bool> {
    let host = sidecar.host();
    let mut opened = sidecar.lock_workspace().await;
    if !generation.is_none_or(|held| state::is_current_workspace(host, held)) {
        return Ok(false);
    }
    sidecar.load_for(load_id);
    let result = if holds(host, &opened, root, generation) {
        info!(sidecar = %sidecar.name(), target = root, "Workspace already open");
        Ok(())
    } else {
        let res = open_workspace_locked(sidecar, &mut opened, root, true).await;
        if res.is_ok() {
            opened.generation = generation;
        }
        res
    };
    crate::load_progress::finished(sidecar, root, result.is_ok());
    drop(opened);
    result.map(|()| true)
}

/// Whether `opened` still holds `target` for `generation`, with unchanged restore policy and inputs.
fn holds(host: &Host, opened: &OpenedWorkspace, target: &str, generation: Option<u64>) -> bool {
    let succeeded = opened
        .started
        .zip(opened.settled)
        .is_some_and(|(started, settled)| settled >= started);
    let same_gen = match (opened.generation, generation) {
        (Some(held), Some(requested)) => held == requested,
        _ => true,
    };
    let same_restore = opened.auto_restore == Some(state::configuration(host).auto_restore_on_open);
    succeeded
        && same_gen
        && same_restore
        && crate::pull_diagnostics::inputs_unchanged(&opened.read)
        && opened
            .target
            .as_deref()
            .is_some_and(|held| native_paths_equal(held, target))
}

/// Open `target` while holding the workspace lock.
pub(crate) async fn open_workspace_locked(
    sidecar: &SidecarManager,
    opened: &mut OpenedWorkspace,
    target: &str,
    restore_stale_inputs: bool,
) -> Result<()> {
    opened.target = Some(target.to_owned());
    opened.started = Some(SystemTime::now());
    opened.folder_projects = crate::paths::folder_project_files(target);
    let config = state::configuration(sidecar.host());
    let auto_restore = restore_stale_inputs && config.auto_restore_on_open;
    configure_diagnostics(sidecar, config.analyzers_enabled, auto_restore).await?;
    configure_active_document(sidecar).await;
    let payload = rmp_serde::to_vec(target).context("serialize workspace path")?;
    let sdk_restore = if auto_restore {
        Some(sidecar.host().nuget.workspace_restores.read().await)
    } else {
        None
    };
    drop(sidecar.request("workspace/open", payload).await?);
    drop(sdk_restore);
    opened.settled = Some(SystemTime::now());
    opened.auto_restore = Some(auto_restore);
    sidecar.workspace_opened();
    opened.read = crate::pull_diagnostics::read_inputs(sidecar, target).await;
    info!("Workspace opened in {} sidecar", sidecar.name());
    Ok(())
}

/// Configure diagnostic analysis without changing compiler-error visibility.
pub(crate) async fn configure_diagnostics(
    sidecar: &SidecarManager,
    analyzers_enabled: bool,
    auto_restore_on_open: bool,
) -> Result<()> {
    // The fourth field is `server.debounce_ms`, the directive reload window
    // [SCRIPT-RELOAD]; the fifth is `fsharp.script_arguments` [SCRIPT-FSX-ARGUMENTS].
    let debounce_ms = sidecar.host().requests.debounce_ms.get();
    let scripts = sidecar.host().script_arguments.get();
    let fields = (
        analyzers_enabled,
        true,
        auto_restore_on_open,
        debounce_ms,
        scripts,
    );
    let payload = rmp_serde::to_vec(&fields)?;
    let _response = sidecar.request("diagnostics/configure", payload).await?;
    Ok(())
}

/// Inform a sidecar which document is active before `workspace/open` so it
/// restores and loads the owning project and its references first ([PERF-PROGRESSIVE-LOAD]).
async fn configure_active_document(sidecar: &SidecarManager) {
    let Some(path) = sidecar.host().active_document.get() else {
        return;
    };
    if let Ok(payload) = rmp_serde::to_vec(&path)
        && let Err(err) = sidecar.request("workspace/activeDocument", payload).await
    {
        debug!(
            sidecar = sidecar.name(),
            %err,
            "workspace/activeDocument hint not accepted by sidecar"
        );
    }
}

/// Push a Serilog minimum level name to a running sidecar via `logging/configure`
/// so `[server] log_level` changes take effect live without restarting (#564).
/// [SIDECAR-OBSERVABILITY]
pub(crate) async fn configure_logging(sidecar: &SidecarManager, level: &str) {
    match rmp_serde::to_vec(&level) {
        Ok(payload) => match sidecar.request("logging/configure", payload).await {
            Ok(_) => info!(
                sidecar = sidecar.name(),
                level, "Logging level applied live to sidecar"
            ),
            Err(err) => warn!(
                sidecar = sidecar.name(),
                %err,
                "logging/configure failed for sidecar"
            ),
        },
        Err(err) => warn!("serialize logging/configure failed: {err:#}"),
    }
}

/// Push analyzer flags from `[analyzers]` in `sharplsp.toml` to a sidecar via
/// `analyzers/configure`. Sidecars that do not register the method ignore it; any
/// failure is logged and never aborts startup. The flags drive the monorepo
/// dead-code analyzer ([ANALYZERS-DEADCODE-SEVERITY]) in both the F# and C# sidecars.
pub(crate) async fn configure_analyzers(sidecar: &SidecarManager, analyzers: &AnalyzersConfig) {
    #[derive(serde::Serialize)]
    struct ConfigureRequest {
        dead_code: bool,
        monorepo: bool,
    }
    let req = ConfigureRequest {
        dead_code: analyzers.dead_code,
        monorepo: analyzers.monorepo,
    };
    match rmp_serde::to_vec(&req) {
        Ok(payload) => match sidecar.request("analyzers/configure", payload).await {
            Ok(_) => info!(
                "Analyzers configured for {} sidecar (dead_code={}, monorepo={})",
                sidecar.name(),
                analyzers.dead_code,
                analyzers.monorepo
            ),
            Err(err) => warn!(
                "analyzers/configure failed for {} sidecar: {err:#}",
                sidecar.name()
            ),
        },
        Err(err) => warn!("serialize analyzers/configure failed: {err:#}"),
    }
}

/// Whether the client chooses the solution itself: VS Code's picker declares
/// `initializationOptions.solutionPicker`, so a root that discovery cannot
/// resolve is the picker's to settle, not an error to show.
pub(crate) fn client_picks_solution(options: Option<&Value>) -> bool {
    options
        .and_then(|options| options.get("solutionPicker"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The solution the editor already knows it will load — configured or
/// remembered — from `initializationOptions.solutionPath`, while the file
/// exists. The host opens it at startup instead of the folder, so no compiler
/// loads the folder first and then the solution. [PERF-PROGRESSIVE-LOAD]
pub(crate) fn client_solution(options: Option<&Value>) -> Option<PathBuf> {
    options
        .and_then(|options| options.get("solutionPath"))
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|path| path.is_file() && crate::workspace_targets::is_solution(path))
}

/// Show the user why the C# workspace did not open. For a root holding several
/// solutions, the sidecar's error names each one and `csharp.solution_path`.
fn show_open_failure(sender: &Sender<Message>, err: &anyhow::Error) {
    let message = format!("SharpLsp couldn't open the C# workspace. {err:#}");
    show_message(sender, MessageType::ERROR, message, "C# workspace failure");
}

/// Show `message` to the user with `window/showMessage`; `notice` names it in the
/// log when the client connection is closed and it cannot be delivered.
pub(crate) fn show_message(
    sender: &Sender<Message>,
    typ: MessageType,
    message: String,
    notice: &str,
) {
    let notification = Notification::new(
        ShowMessage::METHOD.to_owned(),
        ShowMessageParams { typ, message },
    );
    if sender.send(Message::Notification(notification)).is_err() {
        warn!(notice, "Message not shown: the client connection is closed");
    }
}

/// The solution the C# sidecar opens: `csharp.solution_path` from
/// `sharplsp.toml` or the editor's settings, else the workspace root.
pub(crate) struct SolutionChoice {
    /// The workspace root; `None` in single-file mode, which opens per file.
    root: Option<PathBuf>,
    /// The solution the editor remembered, opened while configuration names none.
    selected: Option<PathBuf>,
    /// The path the C# sidecar last opened from configuration.
    target: Option<PathBuf>,
    /// The client connection, where diagnostics publish.
    client: Sender<Message>,
    /// Whether open failures are shown: not when the client picks the solution.
    shows_failures: bool,
}

impl SolutionChoice {
    /// Prefer the configured target, then the editor's startup hint, then discovery.
    /// [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]
    pub(crate) fn new(
        root: Option<&Path>,
        selected: Option<PathBuf>,
        config: &SharpLspConfig,
        client: &Sender<Message>,
        shows_failures: bool,
    ) -> Self {
        let target = root.map(|root| config.csharp.open_target_or(root, selected.as_deref()));
        Self {
            root: root.map(Path::to_path_buf),
            selected,
            target,
            client: client.clone(),
            shows_failures,
        }
    }

    /// The path configuration resolves to: the configured solution, else the root.
    #[cfg(test)]
    pub(crate) fn target(&self) -> Option<&PathBuf> {
        self.target.as_ref()
    }

    /// The configured solution or project, when `csharp.solution_path` names
    /// one: a target that is not the workspace root itself.
    fn configured(&self) -> Option<&PathBuf> {
        let (root, target) = (self.root.as_deref()?, self.target.as_ref()?);
        let same = native_paths_equal(&root.to_string_lossy(), &target.to_string_lossy());
        (!same).then_some(target)
    }

    /// The workspace diagnostics follow: the configured solution, else the root.
    /// It is chosen whether or not a compiler starts, so an F#-only or
    /// engine-less workspace still watches its inputs ([DIAG-ARCHITECTURE-PULL-REFRESH]).
    pub(crate) fn diagnostics_target(&self) -> Option<&PathBuf> {
        self.workspace_targets()[0]
    }

    /// What each compiler would open, before the language gate.
    fn workspace_targets(&self) -> [Option<&PathBuf>; 2] {
        match self.configured() {
            Some(configured) => [Some(configured), Some(configured)],
            None => [self.target.as_ref(), self.root.as_ref()],
        }
    }

    /// What the C# and F# compilers open eagerly; unused languages stay lazy
    /// ([SCRIPT-ROUTE-LAZY]). Implements [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH],
    /// [PERF-PROGRESSIVE-LOAD], and [SIDECAR-LANGUAGE-GATE] (#662).
    pub(crate) fn eager_targets(&self, host: &Host) -> [Option<&PathBuf>; 2] {
        let [csharp, fsharp] = self.workspace_targets();
        let (roslyn, fcs) = self.languages(&host.templates);
        [csharp.filter(|_| roslyn), fsharp.filter(|_| fcs)]
    }

    /// Which languages the active target needs: (C#, F#). [SIDECAR-LANGUAGE-GATE]
    fn languages(&self, templates: &Templates) -> (bool, bool) {
        self.configured().map_or_else(
            || {
                self.root
                    .as_deref()
                    .map_or((false, false), |root| languages_of(root, templates))
            },
            |sln| solution_languages(sln, self.root.as_deref(), templates),
        )
    }

    /// Where open failures are shown, when they are.
    pub(crate) fn report(&self) -> Option<&Sender<Message>> {
        self.shows_failures.then_some(&self.client)
    }

    /// Reopen wanted compilers when settings moved the target so choosing a
    /// solution takes effect live without stranding an in-flight F# open.
    pub(crate) fn settings_changed(
        &mut self,
        host: &Host,
        configuration: &Configuration,
        compilers: [Option<&Arc<SidecarManager>>; 2],
        runtime: &tokio::runtime::Runtime,
    ) {
        if compilers.iter().all(Option::is_none) {
            return;
        }
        let Some((target, config)) = self.moved(configuration) else {
            return;
        };
        if let Err(error) = state::select_workspace(host, &target.to_string_lossy()) {
            warn!(%error, "Chosen solution not recorded for diagnostics");
        }
        let (roslyn, fcs) = self.languages(&host.templates);
        for (sidecar, lang, report) in [
            (compilers[0], roslyn, self.report()),
            (compilers[1], fcs, None),
        ] {
            if let Some(sidecar) = crate::solution_load::wanted(sidecar, lang) {
                let follow_up = OpenFollowUp::new(&config, Some(&self.client), report);
                start_sidecar(Some(sidecar), Some(&target), follow_up, runtime);
            }
        }
    }

    /// The target `configuration` names now, with that configuration, when it
    /// differs from the one last opened. Records it as opened.
    fn moved(&mut self, configuration: &Configuration) -> Option<(PathBuf, SharpLspConfig)> {
        let root = self.root.as_deref()?;
        let config = configuration
            .config()
            .map_err(|err| warn!("Configuration not applied: {err:#}"))
            .ok()?;
        let target = config.csharp.open_target_or(root, self.selected.as_deref());
        let opened = self.target.as_deref().map(Path::to_string_lossy);
        if opened.is_some_and(|opened| native_paths_equal(&opened, &target.to_string_lossy())) {
            return None;
        }
        info!(target = %target.display(), "C# solution changed; reopening the workspace");
        self.target = Some(target.clone());
        Some((target, config))
    }
}

#[cfg(test)]
#[path = "workspace_open_tests.rs"]
mod tests;
