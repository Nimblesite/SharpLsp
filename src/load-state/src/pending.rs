//! The count of read-aheads scheduled but not finished, per solution: pure, so
//! Kani proves it. A walk waits while its solution's count is above zero, so the
//! count must never underflow, must keep one entry per solution, and must reach
//! zero exactly when every announced read-ahead has settled.
//! Implements [PERF-PROGRESSIVE-LOAD].

/// Read-aheads still pending, by solution key; never an entry at zero.
pub type Pending<K> = Vec<(K, usize)>;

/// One more read-ahead of `key` is scheduled.
pub fn announce<K: PartialEq>(pending: &mut Pending<K>, key: K) {
    match pending.iter_mut().find(|(held, _)| *held == key) {
        Some((_, count)) => *count = count.saturating_add(1),
        None => pending.push((key, 1)),
    }
}

/// One read-ahead of `key` finished; a key with none pending is left alone.
pub fn settle<K: PartialEq>(pending: &mut Pending<K>, key: &K) {
    if let Some((_, count)) = pending.iter_mut().find(|(held, _)| held == key) {
        *count = count.saturating_sub(1);
    }
    pending.retain(|(_, count)| *count > 0);
}

/// How many read-aheads of `key` are still to finish.
pub fn count<K: PartialEq>(pending: &Pending<K>, key: &K) -> usize {
    pending
        .iter()
        .find(|(held, _)| held == key)
        .map_or(0, |(_, count)| *count)
}

#[cfg(kani)]
#[path = "pending_proofs.rs"]
mod proofs;
