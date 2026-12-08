//! The count of read-aheads scheduled but not finished, per solution: pure, so
//! Kani proves it. A walk waits while its solution's count is above zero, so the
//! count must never underflow, must keep one entry per solution, and must reach
//! zero exactly when every announced read-ahead has settled.
//! Implements [PERF-PROGRESSIVE-LOAD].

/// Read-aheads still pending, by solution key; never an entry at zero.
pub type Pending<K> = Vec<(K, usize)>;

/// Where `key` sits in `pending`. Indexed loops rather than iterator adapters,
/// so Kani's CBMC backend proves these functions directly.
fn position<K: PartialEq>(pending: &Pending<K>, key: &K) -> Option<usize> {
    let mut index = 0;
    while let Some((held, _)) = pending.get(index) {
        if held == key {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// One more read-ahead of `key` is scheduled.
pub fn announce<K: PartialEq>(pending: &mut Pending<K>, key: K) {
    match position(pending, &key).and_then(|index| pending.get_mut(index)) {
        Some((_, count)) => *count = count.saturating_add(1),
        None => pending.push((key, 1)),
    }
}

/// One read-ahead of `key` finished; a key with none pending is left alone,
/// and a key that reaches zero leaves the list.
pub fn settle<K: PartialEq>(pending: &mut Pending<K>, key: &K) {
    let Some(index) = position(pending, key) else {
        return;
    };
    match pending.get_mut(index) {
        Some((_, count)) if *count > 1 => *count -= 1,
        Some(_) => drop(pending.swap_remove(index)),
        None => {}
    }
}

/// How many read-aheads of `key` are still to finish.
pub fn count<K: PartialEq>(pending: &Pending<K>, key: &K) -> usize {
    position(pending, key)
        .and_then(|index| pending.get(index))
        .map_or(0, |(_, count)| *count)
}

#[cfg(kani)]
#[path = "pending_proofs.rs"]
mod proofs;
