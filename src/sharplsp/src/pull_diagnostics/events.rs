//! Compiler-originated invalidation. Implements [DIAG-IPC-REFRESH].

use std::sync::Arc;

use lsp_server::{Message, Notification};
use tracing::warn;

use crate::host_state::Host;
use crate::sidecar::manager::{CompilerEvent, SidecarManager};

/// Wire both engines' idle notification readers before workspace initialization.
/// `sidecars` are the F# and then the C# engine.
pub fn start(
    sidecars: [Option<&Arc<SidecarManager>>; 2],
    runtime: &tokio::runtime::Runtime,
    sender: &crossbeam_channel::Sender<Message>,
) {
    for (sidecar, fsharp) in sidecars.into_iter().zip([true, false]) {
        let Some(sidecar) = sidecar else { continue };
        let Some(mut notifications) = sidecar.take_notification_receiver() else {
            continue;
        };
        let (sender, sidecar) = (sender.clone(), Arc::clone(sidecar));
        drop(runtime.spawn(async move {
            while let Some(event) = notifications.recv().await {
                let notification = match event {
                    CompilerEvent::Sidecar(notification) => notification,
                    CompilerEvent::LoadProgress(progress) => {
                        send_load_progress(progress, &sender);
                        continue;
                    }
                    CompilerEvent::Warm => {
                        refresh_lenses(sidecar.host(), &sender);
                        continue;
                    }
                };
                let method = notification.method.as_deref();
                if let Err(error) = refresh(sidecar.host(), method, &sender) {
                    warn!(%error, "Sidecar diagnostic event failed");
                }
                if method == Some("diagnostics/refresh") {
                    republish(&sidecar, fsharp, &sender);
                }
            }
        }));
    }
}

/// The readers an edit left behind are checked again: ask for the lens
/// counts they feed. [SHARPLSP-FEATURES-WARM-UP] (#314)
fn refresh_lenses(host: &Host, sender: &crossbeam_channel::Sender<Message>) {
    let asked = crate::target_framework::refresh(host, sender, "workspace/codeLens/refresh");
    if let Err(error) = asked {
        warn!(%error, "Lens refresh after the warm-up not delivered");
    }
}

/// Only the event pump waits for the editor. The IPC reader never does.
fn send_load_progress(event: Notification, sender: &crossbeam_channel::Sender<Message>) {
    if let Err(error) = sender.send(Message::Notification(event)) {
        warn!(%error, "Load progress not delivered");
    }
}

/// Push clients have no refresh request: the documents the compiler lists are
/// reconciled with what was published for them. [SCRIPT-RELOAD-CLOSURE]
fn republish(
    sidecar: &Arc<SidecarManager>,
    fsharp: bool,
    sender: &crossbeam_channel::Sender<Message>,
) {
    let host = sidecar.host();
    if super::state::is_pull(host) {
        return;
    }
    let (sender, sidecar) = (sender.clone(), Arc::clone(sidecar));
    drop(tokio::spawn(async move {
        if let Err(error) = crate::diagnostics::reconcile(&sidecar, fsharp, &sender).await {
            warn!(%error, "Published diagnostics not reconciled");
        }
    }));
}

/// Diagnostic values stay in the query; notifications only mutate its inputs.
fn refresh(
    host: &Host,
    method: Option<&str>,
    sender: &crossbeam_channel::Sender<Message>,
) -> anyhow::Result<()> {
    match method {
        Some("diagnostics/refresh") => {
            super::state::engine_changed(host);
            Ok(())
        }
        Some("workspace/initializationComplete") => {
            let notification = Notification::new(
                "workspace/projectInitializationComplete".to_owned(),
                serde_json::Value::Null,
            );
            sender.send(Message::Notification(notification))?;
            super::state::engine_loaded(host);
            Ok(())
        }
        _ => Ok(()),
    }
}
