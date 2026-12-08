//! Coalescing queued requests: every request keyed by what it asks for joins
//! the one group for that key, in first-arrival order, so one computation per
//! key answers every request queued for it. Kani proves no request is lost,
//! duplicated or answered with another key's result. [PERF-PROGRESSIVE-LOAD]

/// `items` grouped by key, keys in first-arrival order, each group's items in
/// arrival order.
pub fn coalesce<K: PartialEq, I>(items: impl IntoIterator<Item = (K, I)>) -> Vec<(K, Vec<I>)> {
    let mut groups: Vec<(K, Vec<I>)> = Vec::new();
    for (key, item) in items {
        match groups.iter_mut().find(|(held, _)| *held == key) {
            Some((_, members)) => members.push(item),
            None => groups.push((key, vec![item])),
        }
    }
    groups
}

#[cfg(kani)]
#[path = "coalesce_proofs.rs"]
mod proofs;
