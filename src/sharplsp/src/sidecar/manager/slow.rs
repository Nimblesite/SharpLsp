//! A request a compiler has not answered within [`SLOW_REQUEST`] is named once at
//! WARN, and its eventual answer time at INFO, so a wedged compiler is diagnosable
//! from the default log level. Every request still runs to its own budget.
//! [SIDECAR-IPC-TIMEOUT] (#723)
use std::future::Future;
use std::time::{Duration, Instant};

use tracing::{info, warn};

/// How long a compiler may take before its request is called out.
pub(super) const SLOW_REQUEST: Duration = Duration::from_secs(10);

/// Await `work`, warning once when it outlives `after` and reporting how long it took.
pub(super) async fn observed<T>(
    sidecar: &str,
    method: &str,
    after: Duration,
    work: impl Future<Output = T>,
) -> T {
    let started = Instant::now();
    tokio::pin!(work);
    tokio::select! {
        biased;
        answer = &mut work => answer,
        () = tokio::time::sleep(after) => {
            warn!(sidecar, method, after_ms = after.as_millis(), "Sidecar request still unanswered");
            let answer = work.await;
            info!(sidecar, method, ms = started.elapsed().as_millis(), "Slow sidecar request finished");
            answer
        }
    }
}

#[cfg(test)]
#[path = "slow_tests.rs"]
mod tests;
