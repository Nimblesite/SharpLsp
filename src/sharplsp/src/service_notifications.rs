//! The notifications the main loop routes to the connection's services rather
//! than to a document: build watching, cancellation, configuration changes and
//! watched files. Implements [SHARPLSP-ARCHITECTURE-TIERS] and [CONFIG-RESOLUTION-LIVE].

use crossbeam_channel::Sender;
use lsp_server::{Message, Notification};
use tracing::warn;

use crate::HostServices;
use crate::build_monitor::handle_build_watch;
use crate::configuration_live::{self, CONFIGURATION_FILES_CHANGED, Compilers};
use crate::host_state::Host;
use crate::pull_diagnostics;
use crate::verify_host::lifecycle::PROOF_FILES_CHANGED;

/// Route `notif` to the service it belongs to, and give it back when it is not a service's.
pub(crate) fn route(
    host: &Host,
    notif: Notification,
    services: &mut HostServices,
    diagnostic_requests: &pull_diagnostics::requests::Requests,
    compilers: Compilers<'_>,
    runtime: &tokio::runtime::Runtime,
    client: &Sender<Message>,
) -> Option<Notification> {
    if handle_build_watch(&notif, services, runtime, client) {
        return None;
    }
    services.verify.observe(&notif, runtime, client);
    match notif.method.as_str() {
        "$/cancelRequest" => {
            diagnostic_requests.cancel(&notif.params);
            services.profiler.cancel(&notif.params);
            services.verify.cancel(&notif.params);
        }
        "workspace/didChangeConfiguration" => {
            configuration_live::settings_changed(
                host,
                services,
                &notif.params,
                compilers,
                runtime,
                client,
            );
        }
        CONFIGURATION_FILES_CHANGED => {
            configuration_live::reconfigure(host, services, compilers, runtime, client);
        }
        PROOF_FILES_CHANGED => {}
        "workspace/didChangeWatchedFiles" => watched_files(host, notif, compilers, runtime, client),
        _ => return Some(notif),
    }
    None
}

/// Feed changed files to the compilers' diagnostic inputs.
fn watched_files(
    host: &Host,
    notif: Notification,
    compilers: Compilers<'_>,
    runtime: &tokio::runtime::Runtime,
    client: &Sender<Message>,
) {
    if let Err(error) =
        pull_diagnostics::changes::watched(host, notif.params, runtime, compilers, client)
    {
        warn!(%error, "Diagnostic input update failed");
    }
}
