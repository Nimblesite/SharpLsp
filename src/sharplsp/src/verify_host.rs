//! Mounts lspkit's verification engine (`lspkit_server::verify`) in the `SharpLsp`
//! host. Implements [VERIFY-ARCHITECTURE-LSP] and [VERIFY-CONFIG].
//!
//! The engine owns every verification decision; this module only feeds it the
//! workspace root, the `[verify]` configuration and Workspace Trust, routes the
//! `sharplsp.lspVerify.*` commands to it, retires results on edit, re-verifies
//! on save when configured, and pushes `lspVerify/stateChanged` to the editor.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsp_server::{Message, Notification, Request, Response};
use lspkit_server::verify::commands::{Method, command_names as verify_command_names};
use lspkit_server::verify::paths::normalize_string;
use lspkit_server::verify::wire::{VerificationFileReport, VerificationWorkspaceReport, methods};
use lspkit_server::verify::{VerificationService, VerifyConfig, VerifyError, VerifyEvents};
use serde_json::Value;
use tokio::sync::OnceCell;
use tracing::{info, warn};

use crate::command_host::{self, Call, CommandError, InFlight};

#[path = "verify_lifecycle.rs"]
pub mod lifecycle;
#[path = "verify_lsp.rs"]
pub mod lsp;
#[path = "verify_rechecks.rs"]
mod rechecks;
use crate::config_verify;
use crate::host_state::Host;
use crate::paths;
use crate::verifiers::install::{Installer, installing};

/// The host prefix of every verify command: `sharplsp.lspVerify.<action>`.
const COMMAND_PREFIX: &str = "sharplsp";

/// Pushes every aggregated state change to the editor.
struct Events {
    /// The host root, whose open documents say how the editor spells each path.
    host: Host,
    /// The LSP connection's outbound channel.
    sender: crossbeam_channel::Sender<Message>,
    /// The workspace folder, when the editor opened it through a link.
    folder: Option<Linked>,
}

/// A folder the editor opened through a link. The engine reports real paths, and an editor
/// marks only the files it knows by name.
struct Linked {
    /// The folder as the editor spells it.
    opened: PathBuf,
    /// Where it really is.
    real: PathBuf,
}

impl Linked {
    /// The link `root` is, if it is one.
    fn of(root: &Path) -> Option<Self> {
        let real = paths::canonical_buf(root)?;
        (!paths::same_native_path(root, &real)).then(|| Self {
            opened: root.to_path_buf(),
            real,
        })
    }

    /// Spell every file in `report` that lies in the folder as the editor does.
    fn respell(&self, report: &mut Value) {
        match report {
            Value::Array(items) => items.iter_mut().for_each(|item| self.respell(item)),
            Value::Object(fields) => {
                for (name, value) in fields {
                    match value {
                        Value::String(path) if FILE_FIELDS.contains(&name.as_str()) => {
                            if let Some(rest) = paths::relative_to(Path::new(path), &self.real) {
                                *path = self.opened.join(rest).to_string_lossy().into_owned();
                            }
                        }
                        _ => self.respell(value),
                    }
                }
            }
            _ => {}
        }
    }
}

/// The report fields that hold a path.
const FILE_FIELDS: [&str; 3] = ["file_path", "source_file", "proof_file"];

impl VerifyEvents for Events {
    fn on_state_changed(&self, report: &VerificationWorkspaceReport) {
        let latest = Some(Arc::new(report.clone()));
        let previous = self.host.verification.set(latest);
        let previous = previous.as_deref();
        if lsp::shown_on_lenses(previous) != lsp::shown_on_lenses(Some(report))
            && let Err(error) = crate::target_framework::refresh(
                &self.host,
                &self.sender,
                "workspace/codeLens/refresh",
            )
        {
            warn!(%error, "code lenses not refreshed");
        }
        let Ok(mut params) = serde_json::to_value(report) else {
            warn!("verify state change dropped: report did not serialise");
            return;
        };
        if let Some(folder) = &self.folder {
            folder.respell(&mut params);
        }
        let notice = Notification::new(methods::STATE_CHANGED.to_owned(), params);
        let published = report
            .files
            .iter()
            .filter(|file| is_proof_file(Path::new(&file.file_path)))
            .filter(|file| lsp::problems_changed(previous, file))
            .filter_map(|file| lsp::publication(file, &|path| self.uri_of(path)));
        let sent = std::iter::once(Message::Notification(notice))
            .chain(published)
            .all(|message| self.sender.send(message).is_ok());
        if !sent {
            warn!("verify state change dropped: connection closed");
        }
    }
}

impl Events {
    /// The URI the editor opened `path` under, so diagnostics land on the document
    /// the user sees even through a symlink; a closed file's own URI otherwise.
    fn uri_of(&self, path: &str) -> Option<String> {
        let open = self.host.vfs.uri_for_path(path);
        open.map(|uri| uri.as_str().to_owned())
            .or_else(|| paths::native_path_to_uri(Path::new(path)).ok())
    }
}

impl std::fmt::Debug for Events {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Events").finish_non_exhaustive()
    }
}

/// True for a file only the engine reports on; C# and F# files, bridged or not,
/// keep the compilers' own diagnostics, lenses and actions.
fn is_proof_file(path: &Path) -> bool {
    crate::document_kind::Engine::of_language(path).is_none()
}

/// The mounted engine, its in-flight commands and the save policy.
pub struct VerifyHost {
    /// The host root: the latest report and the open documents.
    state: Host,
    /// The workspace folder.
    root: PathBuf,
    /// The engine; cloned into every in-flight request task.
    service: Arc<VerificationService>,
    /// In-flight commands, cancellable by `$/cancelRequest`.
    in_flight: InFlight,
    /// Provides the systems' tools ([VERIFY-INSTALL]).
    installer: Arc<Installer>,
    /// The checks saves started.
    rechecks: rechecks::Rechecks,
    /// `[verify].verify_on_save`.
    verify_on_save: bool,
    /// Verifiers that generate tests: fixed for the engine's lifetime, read once
    /// because every capability read runs each installed tool.
    generators: Arc<OnceCell<Vec<String>>>,
}

impl VerifyHost {
    /// Mount the engine over `root` with `config` and `state`'s Workspace Trust.
    pub fn mount(
        state: &Host,
        root: &Path,
        config: &config_verify::VerifyConfig,
        sender: &crossbeam_channel::Sender<Message>,
    ) -> Self {
        Self::mount_with(
            Installer::pinned(state, sender),
            state,
            root,
            config,
            sender,
        )
    }

    /// [`Self::mount`] with the tools `installer` provides.
    fn mount_with(
        installer: Arc<Installer>,
        state: &Host,
        root: &Path,
        config: &config_verify::VerifyConfig,
        sender: &crossbeam_channel::Sender<Message>,
    ) -> Self {
        let events = Arc::new(Events {
            host: state.clone(),
            sender: sender.clone(),
            folder: Linked::of(root),
        });
        let service = Arc::new(VerificationService::new(installing(&installer), events));
        service.set_workspace_root(Some(root.to_path_buf()));
        let mut host = Self {
            state: state.clone(),
            root: root.to_path_buf(),
            service,
            installer,
            in_flight: InFlight::default(),
            rechecks: rechecks::Rechecks::default(),
            verify_on_save: config.verify_on_save,
            generators: Arc::default(),
        };
        host.configure(config, state.workspace_trusted.get());
        info!(
            commands = Self::command_names().len(),
            "verification mounted"
        );
        host
    }

    /// Apply a new `[verify]` table or Workspace Trust decision.
    pub fn configure(&mut self, config: &config_verify::VerifyConfig, trusted: bool) {
        self.verify_on_save = config.verify_on_save;
        self.installer.configure(config.install_tools);
        self.service.update_config(engine_config(config, trusted));
    }

    /// Every `workspace/executeCommand` name the server advertises for verification.
    pub fn command_names() -> Vec<String> {
        verify_command_names(COMMAND_PREFIX)
    }

    /// Route a verify `workspace/executeCommand`; false when `req` is not one.
    pub fn dispatch(
        &mut self,
        req: &Request,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) -> bool {
        if req.method != "workspace/executeCommand" {
            return false;
        }
        let Some((command, arguments)) = command_host::command_call(&req.params) else {
            return false;
        };
        if lspkit_server::verify::commands::method_for(COMMAND_PREFIX, command).is_none() {
            return false;
        }
        let refuse = |reason: &str| error(&VerifyError::InvalidParams(reason.to_owned()));
        let Some(params) =
            command_host::accept(Call::new(&req.id, "verify", arguments), refuse, sender)
        else {
            return true;
        };
        let (service, command) = (Arc::clone(&self.service), command.to_owned());
        let installer = Arc::clone(&self.installer);
        let (state, checked) = (self.state.clone(), buffer_checked(&params));
        let root = self.root.clone();
        let work = async move {
            let trusted = state.workspace_trusted.get();
            let params = placed(&command, params, root, trusted).await?;
            let answer = dispatched(&service, &installer, &command, params).await;
            lifecycle::retire_unsaved(&service, &state, checked.as_deref());
            answer
        };
        self.in_flight
            .spawn(&req.id, "verify", work, runtime, sender);
        true
    }

    /// Answer `textDocument/codeLens` and `textDocument/codeAction` for a proof file
    /// the engine holds a report about; C# and F# files, bridged or not, stay with the
    /// compilers' own lenses and actions, and every other request with the server.
    pub fn answer_document(
        &mut self,
        req: &Request,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) -> bool {
        let lens = req.method == "textDocument/codeLens";
        if !lens && req.method != "textDocument/codeAction" {
            return false;
        }
        let Some(shown) = document_path(&req.params).filter(|path| is_proof_file(path)) else {
            return false;
        };
        let shown = normalize_string(&shown);
        let Some(report) = self.report_on(&shown) else {
            return false;
        };
        if lens {
            let workspace = self.state.verification.get();
            let lenses = lsp::code_lenses(workspace.as_deref(), &shown);
            command_host::send(sender, Response::new_ok(req.id.clone(), lenses), "verify");
            return true;
        }
        let (service, generators) = (Arc::clone(&self.service), Arc::clone(&self.generators));
        let work = async move {
            let generators = generators.get_or_init(|| test_generators(&service)).await;
            Ok(lsp::code_actions(
                &report,
                generators.contains(&report.verifier_id),
            ))
        };
        self.in_flight
            .spawn(&req.id, "verify", work, runtime, sender);
        true
    }

    /// The report on the proof file `shown`, or on the project that declares guarantees in it.
    fn report_on(&self, shown: &str) -> Option<VerificationFileReport> {
        let own = self.service.file_report(Path::new(shown));
        own.or_else(|| {
            let workspace = self.state.verification.get();
            let mut files = workspace.iter().flat_map(|report| &report.files);
            let declares = |file: &&VerificationFileReport| {
                file.obligations.iter().any(|row| row.file_path == shown)
            };
            files.find(declares).cloned()
        })
    }

    /// Consume a `$/cancelRequest`; unknown and completed IDs are harmless.
    pub fn cancel(&mut self, params: &Value) {
        self.in_flight.cancel(params);
    }
}

/// Answer `command`, telling the user of every tool it could not have: the engine's report on
/// a whole workspace leaves out the files that failed ([VERIFY-INSTALL-FAILURES]).
async fn dispatched(
    service: &VerificationService,
    installer: &Installer,
    command: &str,
    params: Value,
) -> Result<Value, CommandError> {
    use lspkit_server::verify::commands::method_for;
    let checks = method_for(COMMAND_PREFIX, command)
        .is_some_and(|method| !matches!(method, Method::Capabilities | Method::DetectTools));
    if checks {
        installer.forget_refusals();
    }
    let answer = service.dispatch_command(COMMAND_PREFIX, command, params);
    let answer = answer.await;
    if checks {
        installer.tell(answer.is_err());
    }
    let answer = answer.map(|answer| installer.describe(&service.context(), answer));
    answer.map(lsp::by_name).map_err(|e| error(&e))
}

/// The `params` of `command`, with generated tests sent where they compile. The engine
/// refuses an untrusted workspace and malformed parameters itself.
async fn placed(
    command: &str,
    params: Value,
    root: PathBuf,
    trusted: bool,
) -> Result<Value, CommandError> {
    let method = lspkit_server::verify::commands::method_for(COMMAND_PREFIX, command);
    if !trusted || method != Some(Method::GenerateTests) {
        return Ok(params);
    }
    let Ok(request) = serde_json::from_value(params.clone()) else {
        return Ok(params);
    };
    let place = move || crate::verifiers::generated_tests::place(request, &root);
    let failed = |reason: String| error(&VerifyError::Other(reason));
    let request = tokio::task::spawn_blocking(place)
        .await
        .map_err(|e| failed(e.to_string()))?
        .map_err(|e| error(&e))?;
    serde_json::to_value(request).map_err(|e| failed(e.to_string()))
}

/// The IDs of the verifiers that generate tests.
async fn test_generators(service: &VerificationService) -> Vec<String> {
    let verifiers = service.capabilities().await.verifiers.into_iter();
    verifiers
        .filter(|verifier| verifier.capabilities.code_generation)
        .map(|verifier| verifier.id)
        .collect()
}

/// The engine configuration for `config` under Workspace Trust `trusted`.
fn engine_config(config: &config_verify::VerifyConfig, trusted: bool) -> VerifyConfig {
    let tool_paths = config
        .paths
        .iter()
        .filter(|(_, path)| !path.is_empty())
        .map(|(id, path)| (id.name().to_owned(), path.clone()))
        .collect();
    let verifiers = config.verifiers.iter();
    let verifiers = verifiers.map(|id| id.name().to_owned()).collect();
    VerifyConfig {
        verifiers,
        verify_on_save: config.verify_on_save,
        timeout_secs: config.timeout_secs,
        default_fuel: config.options.muro.fuel,
        tool_paths,
        trusted_workspace: trusted,
        ..VerifyConfig::default()
    }
}

/// The file whose buffer, not its file, `params` asks to verify.
fn buffer_checked(params: &Value) -> Option<PathBuf> {
    let _text = params.get("content")?.as_str()?;
    params.get("file_path")?.as_str().map(PathBuf::from)
}

/// The native path of a text-document notification's `textDocument.uri`.
fn document_path(params: &Value) -> Option<PathBuf> {
    let uri = crate::dispatch::request_document_uri(params)?;
    paths::uri_to_path(uri.as_str()).ok().map(PathBuf::from)
}

/// A verify error as the command's JSON-RPC error.
fn error(error: &VerifyError) -> CommandError {
    command_host::command_error(error.code(), error.to_string())
}

#[cfg(test)]
#[path = "verify_host_tests.rs"]
mod tests;
