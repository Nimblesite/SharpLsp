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
use lspkit_server::verify::commands::command_names as verify_command_names;
use lspkit_server::verify::wire::{VerificationWorkspaceReport, VerifyFileParams, methods};
use lspkit_server::verify::{VerificationService, VerifyConfig, VerifyError, VerifyEvents};
use serde_json::Value;
use tokio::sync::OnceCell;
use tracing::{info, warn};

use crate::command_host::{self, Call, CommandError, InFlight};

#[path = "verify_lsp.rs"]
mod lsp;
use crate::config_verify;
use crate::host_state::Host;
use crate::paths;

/// The host prefix of every verify command: `sharplsp.lspVerify.<action>`.
const COMMAND_PREFIX: &str = "sharplsp";

/// Pushes every aggregated state change to the editor.
struct Events {
    /// The host root, whose open documents say how the editor spells each path.
    host: Host,
    /// The LSP connection's outbound channel.
    sender: crossbeam_channel::Sender<Message>,
}

impl VerifyEvents for Events {
    fn on_state_changed(&self, report: &VerificationWorkspaceReport) {
        let Ok(params) = serde_json::to_value(report) else {
            warn!("verify state change dropped: report did not serialise");
            return;
        };
        let notice = Notification::new(methods::STATE_CHANGED.to_owned(), params);
        let published = report
            .files
            .iter()
            .filter(|file| is_proof_file(Path::new(&file.file_path)))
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
    /// The engine; cloned into every in-flight request task.
    service: Arc<VerificationService>,
    /// In-flight commands, cancellable by `$/cancelRequest`.
    in_flight: InFlight,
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
        let events = Arc::new(Events {
            host: state.clone(),
            sender: sender.clone(),
        });
        let service = Arc::new(VerificationService::with_default_backends(events));
        service.set_workspace_root(Some(root.to_path_buf()));
        let mut host = Self {
            service,
            in_flight: InFlight::default(),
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
        let work = async move {
            service
                .dispatch_command(COMMAND_PREFIX, &command, params)
                .await
                .map_err(|e| error(&e))
        };
        self.in_flight
            .spawn(&req.id, "verify", work, runtime, sender);
        true
    }

    /// Answer `textDocument/codeLens` and `textDocument/codeAction` for a proof file
    /// the engine holds a report for; C# and F# files, bridged or not, stay with the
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
        let Some(report) = document_path(&req.params)
            .filter(|p| is_proof_file(p))
            .and_then(|p| self.service.file_report(&p))
        else {
            return false;
        };
        if lens {
            let lenses = Response::new_ok(req.id.clone(), lsp::code_lenses(&report));
            command_host::send(sender, lenses, "verify");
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

    /// Consume a `$/cancelRequest`; unknown and completed IDs are harmless.
    pub fn cancel(&mut self, params: &Value) {
        self.in_flight.cancel(params);
    }

    /// Follow the document lifecycle: an edit retires its results at once, a close
    /// forgets them and clears a proof file's diagnostics, and a save re-verifies
    /// when `verify_on_save` is set.
    pub fn observe(
        &self,
        notif: &Notification,
        runtime: &tokio::runtime::Runtime,
        sender: &crossbeam_channel::Sender<Message>,
    ) {
        let Some(path) = document_path(&notif.params) else {
            return;
        };
        match notif.method.as_str() {
            "textDocument/didChange" => drop(self.service.on_document_changed(&path)),
            "textDocument/didClose" => self.forget(&path, &notif.params, sender),
            "textDocument/didSave" if self.verify_on_save => self.verify_saved(&path, runtime),
            _ => {}
        }
    }

    /// Forget a closed file; a proof file the engine reported on loses its diagnostics.
    fn forget(&self, path: &Path, params: &Value, sender: &crossbeam_channel::Sender<Message>) {
        let reported = self.service.file_report(path);
        self.service.forget_document(path);
        let cleared = reported
            .filter(|_| is_proof_file(path))
            .and_then(|_| lsp::clearance(params));
        if cleared.is_some_and(|message| sender.send(message).is_err()) {
            warn!("verify diagnostics clear dropped: connection closed");
        }
    }

    /// Re-verify a saved file its verifier handles; other files are ignored.
    fn verify_saved(&self, path: &Path, runtime: &tokio::runtime::Runtime) {
        let service = Arc::clone(&self.service);
        let params = VerifyFileParams {
            file_path: path.to_string_lossy().into_owned(),
            verifier_id: None,
            content: None,
            fuel: None,
            timeout_secs: None,
            generate_tests: None,
        };
        drop(runtime.spawn(async move {
            match service.verify_file(&params).await {
                Ok(_) | Err(VerifyError::VerifierNotFound(_)) => {}
                Err(error) => warn!(%error, "verify on save failed"),
            }
        }));
    }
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
        .entries()
        .into_iter()
        .filter(|(_, path)| !path.is_empty())
        .map(|(tool, path)| (tool.to_owned(), path.to_owned()))
        .collect();
    let verifiers = config
        .verifiers
        .iter()
        .filter_map(|id| serde_json::to_value(id).ok())
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    VerifyConfig {
        verifiers,
        verify_on_save: config.verify_on_save,
        timeout_secs: config.timeout_secs,
        default_fuel: config.default_fuel,
        generate_tests_on_verify: config.generate_tests_on_verify,
        tool_paths,
        trusted_workspace: trusted,
    }
}

/// The native path of a text-document notification's `textDocument.uri`.
fn document_path(params: &Value) -> Option<PathBuf> {
    let uri = params.get("textDocument")?.get("uri")?.as_str()?;
    paths::uri_to_path(uri).ok().map(PathBuf::from)
}

/// A verify error as the command's JSON-RPC error.
fn error(error: &VerifyError) -> CommandError {
    command_host::command_error(error.code(), error.to_string())
}

#[cfg(test)]
#[path = "verify_host_tests.rs"]
mod tests;
