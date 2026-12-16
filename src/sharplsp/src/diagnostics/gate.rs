//! The push gate: which fetch may still publish for a document, and whether
//! its latest publication is provisional. Implements [DIAG-PUSH-GATE].
//!
//! Both maps hold only documents in play: a close retires the document, and
//! a settled set leaves the provisional set, so neither outlives its files.

use std::collections::{HashMap, HashSet};

use lsp_types::Uri;
use lspkit_server::CancellationToken;

use crate::host_state::Host;

/// Which fetch may still publish for each document. [SHARPLSP-ARCHITECTURE-STATE]
#[derive(Default)]
pub(crate) struct Gate {
    /// Source of every push generation, across all documents. One shared counter
    /// is what lets a close forget a document: its reopened pushes draw numbers
    /// no fetch begun before the close can hold (GitHub #160).
    generation: u64,
    /// Latest push generation and its cancellation token per open or pushed
    /// document URI: a completed fetch older than the newest known text must not
    /// publish, superseding or closing a document cancels its in-flight compiler
    /// check (#681), and the newest generation retries until published or superseded.
    pub(super) newest: HashMap<String, (u64, CancellationToken)>,
    /// URIs whose LATEST publication still carries the restore-pending code — a
    /// tier-2 placeholder that a background restore is about to replace. While a
    /// document is here, a semantic response must not reach the editor before
    /// its diagnostics are re-fetched and republished
    /// ([`super::converge_provisional`]); otherwise completion or hover can reveal
    /// the restored tier-1 references while the placeholder's phantom `CS0246`s
    /// are still the published truth. Implements
    /// [SCRIPT-FILEBASED-REFERENCES-FALLBACK].
    pub(super) provisional: HashSet<String>,
}

impl Gate {
    /// Whether the fetch of `generation` may publish `uri`, recording when it may
    /// whether what it publishes is `provisional`.
    pub(super) fn admit(&mut self, uri: &Uri, generation: u64, provisional: bool) -> bool {
        let newest = self.newest.get(uri.as_str()).map(|entry| entry.0);
        if newest != Some(generation) {
            tracing::debug!(
                uri = uri.as_str(),
                generation,
                ?newest,
                "Publication superseded"
            );
            return false;
        }
        let _changed = if provisional {
            self.provisional.insert(uri.to_string())
        } else {
            self.provisional.remove(uri.as_str())
        };
        true
    }
}

/// Register a new push generation for `uri`, cancelling any previous in-flight
/// fetch for the same document (#681).
pub(super) fn begin_generation(host: &Host, uri: &Uri) -> (u64, CancellationToken) {
    let token = CancellationToken::new();
    let (generation, previous) = host.gate.update(|gate| {
        gate.generation = gate.generation.wrapping_add(1);
        let entry = (gate.generation, token.clone());
        (gate.generation, gate.newest.insert(uri.to_string(), entry))
    });
    if let Some((_, previous)) = previous {
        previous.cancel();
    }
    (generation, token)
}

/// Register a new push generation for `uri`, superseding in-flight fetches.
#[cfg(test)]
pub(super) fn next_generation(host: &Host, uri: &Uri) -> u64 {
    begin_generation(host, uri).0
}

/// Whether `generation` is still the newest push generation for `uri`.
pub(super) fn is_current(host: &Host, uri: &Uri, generation: u64) -> bool {
    current_generation(host, uri) == Some(generation)
}

/// The newest push generation registered for `uri`, if any.
pub(super) fn current_generation(host: &Host, uri: &Uri) -> Option<u64> {
    host.gate
        .read(|gate| gate.newest.get(uri.as_str()).map(|entry| entry.0))
}

/// Forget a closed document: cancel its in-flight fetch and mark it superseded.
/// What is shown for it is cleared, so nothing of it stays provisional.
pub(super) fn retire(host: &Host, uri: &Uri) {
    let retired = host.gate.update(|gate| {
        let _was_provisional = gate.provisional.remove(uri.as_str());
        gate.newest.remove(uri.as_str())
    });
    if let Some((_, token)) = retired {
        token.cancel();
    }
}

/// Whether the latest publication for `uri` is a tier-2 placeholder that a
/// background restore is about to replace. [SCRIPT-FILEBASED-REFERENCES-FALLBACK]
pub fn published_set_is_provisional(host: &Host, uri: &Uri) -> bool {
    host.gate
        .read(|gate| gate.provisional.contains(uri.as_str()))
}

/// Every document with a push generation: published, or being fetched.
pub(super) fn tracked(host: &Host) -> Vec<String> {
    host.gate.read(|gate| gate.newest.keys().cloned().collect())
}
