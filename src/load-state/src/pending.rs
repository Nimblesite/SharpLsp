//! The count of read-aheads scheduled but not finished, per solution: pure, so
//! Kani proves it. A walk waits while its solution's count is above zero, so the
//! count must never underflow, must keep one entry per solution, and must reach
//! zero exactly when every announced read-ahead has settled.
//! Implements [PERF-PROGRESSIVE-LOAD].

use crate::table::{Table, position};

/// Read-aheads still pending, by solution key; never an entry at zero.
pub type Pending<K> = Vec<(K, usize)>;

/// One more read-ahead of `key` is scheduled.
pub fn announce<K: PartialEq>(pending: &mut impl Table<K, usize>, key: K) {
    match position(pending, &key).and_then(|index| pending.entry_mut(index)) {
        Some((_, count)) => *count = count.saturating_add(1),
        None => pending.append(key, 1),
    }
}

/// One read-ahead of `key` finished; a key with none pending is left alone,
/// and a key that reaches zero leaves the table.
pub fn settle<K: PartialEq>(pending: &mut impl Table<K, usize>, key: &K) {
    let Some(index) = position(pending, key) else {
        return;
    };
    match pending.entry_mut(index) {
        Some((_, count)) if *count > 1 => *count -= 1,
        Some(_) => pending.remove(index),
        None => {}
    }
}

/// How many read-aheads of `key` are still to finish.
pub fn count<K: PartialEq>(pending: &impl Table<K, usize>, key: &K) -> usize {
    position(pending, key)
        .and_then(|index| pending.entry(index))
        .map_or(0, |(_, count)| *count)
}

#[cfg(kani)]
#[path = "pending_proofs.rs"]
mod proofs;
