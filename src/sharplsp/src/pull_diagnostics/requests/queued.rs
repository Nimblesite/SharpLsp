//! Ingress registrations, held from the protocol reader until the loop prepares
//! the request. [DIAG-ANALYSIS-CANCELLATION] [LSP-PULL-CANCELLATION]
//!
//! The reader registers a request before the foreground loop, which may be busy,
//! sees it, so an immediate `$/cancelRequest` is never lost. lspkit's
//! [`QueuedRequest`] owns that registration, and dropping it early would release it.

use std::collections::HashMap;

use lspkit_server::{QueuedRequest, RequestId};

use crate::host_state::Host;

/// The reader's registrations that no dispatch has adopted yet.
pub(crate) type Queued = HashMap<RequestId, QueuedRequest>;

/// Keep `guard` until its request is prepared. A reused ID replaces, and so
/// releases, the older registration.
pub(super) fn hold(host: &Host, guard: QueuedRequest) {
    let replaced = host
        .pull
        .queued
        .update(|queued| queued.insert(guard.id().clone(), guard));
    drop(replaced);
}

/// Release `id`'s ingress registration once `prepare` has adopted it, or
/// refused it: a prepared request keeps the control it adopted.
pub(super) fn release(host: &Host, id: &RequestId) {
    drop(host.pull.queued.update(|queued| queued.remove(id)));
}
