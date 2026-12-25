//! Push clients: the files a compiler lists changed, as when a file-based
//! app's root gains or drops an `#:include`, a watched change removes a
//! source or a whole folder, or another solution is loaded. What was
//! published for a file that left is cleared, and a file that entered is
//! published. Implements [SCRIPT-RELOAD-CLOSURE] and [DIAG-PUSH-GATE].

use std::collections::HashSet;

use anyhow::Result;
use lsp_server::Message;
use lsp_types::Uri;

use super::gate;
use crate::paths;
use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::LangId;
use crate::vfs::Vfs;

/// The tracked document `uri` when `sidecar`'s compiler no longer lists it and
/// the editor does not hold it open: an open document answers for itself.
fn left(uri: &str, fsharp: bool, listed: &HashSet<String>, vfs: &Vfs) -> Option<Uri> {
    let path = paths::uri_to_path(uri).ok()?;
    let owned = paths::is_fsharp_diagnostic_input(&path) == fsharp;
    let gone = !listed.contains(&paths::comparison_key(&path));
    let closed = vfs.get_content_for_path_canonical(&path).is_none();
    (owned && gone && closed)
        .then(|| paths::path_to_lsp_uri(&path).ok())
        .flatten()
}

/// Clear what is published for every tracked document `sidecar` owns and no
/// longer lists, `listed` being what it lists now: an unlisted file has no
/// compiler truth left, so nothing may stay shown for it (#636).
///
/// # Errors
/// The client is gone.
pub(super) fn clear_left(
    sidecar: &SidecarManager,
    listed: &[String],
    sender: &crossbeam_channel::Sender<Message>,
) -> Result<()> {
    let host = sidecar.host();
    let fsharp = sidecar.language() == Some(LangId::FSharp);
    let keys: HashSet<String> = listed
        .iter()
        .map(|path| paths::comparison_key(path))
        .collect();
    for uri in gate::tracked(host) {
        if let Some(uri) = left(&uri, fsharp, &keys, &host.vfs) {
            super::clear(host, sender, uri)?;
        }
    }
    Ok(())
}

/// Bring what is published in line with the documents `sidecar` lists now.
///
/// # Errors
/// The compiler could not list its documents, or the client is gone.
pub async fn reconcile(
    sidecar: &SidecarManager,
    sender: &crossbeam_channel::Sender<Message>,
) -> Result<()> {
    let host = sidecar.host();
    let config = crate::pull_diagnostics::state::configuration(host);
    let filter = &config.project_filter;
    let listed = crate::pull_diagnostics::paths_for_sidecar(sidecar, filter).await?;
    clear_left(sidecar, &listed, sender)?;
    let entered = listed.iter().filter(|_| config.solution_wide_analysis);
    for path in entered {
        let uri = paths::path_to_lsp_uri(path)?;
        if gate::current_generation(host, &uri).is_none() {
            super::publish_entered(sidecar, sender, &uri, path).await;
        }
    }
    Ok(())
}
