//! Diagnostic publication orchestration — selecting the owning sidecar for a
//! document and refreshing, converging, and republishing diagnostics on the
//! push path. Implements [NETFX-CONTEXT].

use std::sync::Arc;

use lsp_server::Connection;
use lsp_types::Uri;
use tracing::warn;

use crate::diagnostics;
use crate::document_kind::Engine;
use crate::host_state::Host;
use crate::paths;
use crate::pull_diagnostics;
use crate::sidecar::manager::SidecarManager;

/// Select the sidecar that owns a document, via the single [`Engine::of_uri`]
/// classifier: F# sources, scripts, `.fsproj` and `fsharplint.json` to FCS; C#
/// sources, templates and shared build/policy inputs to Roslyn; files no
/// compiler reads (Markdown, Rust, JSON) to neither (#662, #670).
/// Implements [SIDECAR-LANGUAGE-GATE].
pub(crate) fn sidecar_for_uri<'a>(
    host: &Host,
    uri: &Uri,
    csharp: Option<&'a Arc<SidecarManager>>,
    fsharp: Option<&'a Arc<SidecarManager>>,
) -> Option<&'a Arc<SidecarManager>> {
    match Engine::of_uri(uri, &host.templates)? {
        Engine::CSharp => csharp,
        Engine::FSharp => fsharp,
    }
}

/// Re-fetch and republish a document's diagnostics before a semantic response
/// is sent, while the latest publication is still a provisional tier-2
/// placeholder. On the serialized sidecar transport this fetch runs strictly
/// after the request that produced the semantic answer, so the corrected
/// diagnostic set always precedes a tier-1-revealing answer on the client
/// stream. [SCRIPT-FILEBASED-REFERENCES-FALLBACK], [DIAG-PUSH-GATE]
pub(crate) fn converge_provisional_publication(
    host: &Host,
    uri: Option<&Uri>,
    runtime: &tokio::runtime::Handle,
    csharp_sidecar: Option<&Arc<SidecarManager>>,
    fsharp_sidecar: Option<&Arc<SidecarManager>>,
    sender: &crossbeam_channel::Sender<lsp_server::Message>,
) {
    let Some(uri) = uri else { return };
    if !diagnostics::published_set_is_provisional(host, uri) {
        return;
    }
    let Some(sidecar) = sidecar_for_uri(host, uri, csharp_sidecar, fsharp_sidecar) else {
        return;
    };
    let Ok(file_path) = paths::uri_to_path(uri.as_str()) else {
        return;
    };
    runtime.block_on(diagnostics::converge_provisional(
        sidecar, sender, uri, &file_path,
    ));
}

/// Re-publish every open document's diagnostics, returning once each is out: a
/// framework switch changes which `#if` branches compile, and the editor hears
/// of the switch only after them. [NETFX-CONTEXT]
pub(crate) fn republish_open_diagnostics(
    host: &Host,
    runtime: &tokio::runtime::Handle,
    csharp_sidecar: Option<&Arc<SidecarManager>>,
    fsharp_sidecar: Option<&Arc<SidecarManager>>,
    sender: &crossbeam_channel::Sender<lsp_server::Message>,
) {
    if pull_diagnostics::state::is_pull(host) {
        if let Err(error) = pull_diagnostics::state::invalidate(host) {
            warn!(%error, "Framework diagnostic refresh failed");
        }
        return;
    }
    let open = host
        .vfs
        .iter()
        .filter_map(|entry| push_target(host, entry.key(), csharp_sidecar, fsharp_sidecar))
        .collect();
    diagnostics::publish_now(host, runtime, open, sender);
}

/// Where a document's diagnostics come from: the sidecar its language routes
/// to, and its native path.
fn push_target(
    host: &Host,
    uri: &Uri,
    csharp_sidecar: Option<&Arc<SidecarManager>>,
    fsharp_sidecar: Option<&Arc<SidecarManager>>,
) -> Option<diagnostics::PushTarget> {
    let sidecar = sidecar_for_uri(host, uri, csharp_sidecar, fsharp_sidecar)?;
    let file_path = paths::uri_to_path(uri.as_str()).ok()?;
    Some((Arc::clone(sidecar), uri.clone(), file_path))
}

/// Spawn a background diagnostic request for the given URI.
///
/// Routes to the correct sidecar based on the document's language.
pub(crate) fn trigger_diagnostics(
    host: &Host,
    uri: &Uri,
    runtime: &tokio::runtime::Runtime,
    csharp_sidecar: Option<&Arc<SidecarManager>>,
    fsharp_sidecar: Option<&Arc<SidecarManager>>,
    connection: &Connection,
) {
    if pull_diagnostics::state::is_pull(host) {
        if let Err(error) = pull_diagnostics::state::invalidate(host) {
            warn!(%error, "Diagnostic dependencies could not be invalidated");
        }
        return;
    }
    let Some((sidecar, uri, file_path)) = push_target(host, uri, csharp_sidecar, fsharp_sidecar)
    else {
        return;
    };
    diagnostics::request_in_background(
        runtime.handle(),
        sidecar,
        connection.sender.clone(),
        uri,
        file_path,
    );
}
