//! Coalescing queued requests: every request keyed by what it asks for joins
//! the one group for that key, in first-arrival order, so one computation per
//! key answers every request queued for it. Kani proves no request is lost,
//! duplicated or answered with another key's result. [PERF-PROGRESSIVE-LOAD]

use crate::table::{Table, position};

/// A group's members: the requests one computation answers.
pub trait Members<I> {
    /// A group of one.
    fn first(item: I) -> Self;
    /// One more member, after the others.
    fn join(&mut self, item: I);
}

impl<I> Members<I> for Vec<I> {
    fn first(item: I) -> Self {
        vec![item]
    }

    fn join(&mut self, item: I) {
        self.push(item);
    }
}

/// `items` added to `groups` by key, keys in first-arrival order, each group's
/// members in arrival order.
pub fn coalesce_into<K: PartialEq, I, M: Members<I>>(
    items: impl IntoIterator<Item = (K, I)>,
    groups: &mut impl Table<K, M>,
) {
    for (key, item) in items {
        match position(groups, &key).and_then(|index| groups.entry_mut(index)) {
            Some((_, members)) => members.join(item),
            None => groups.append(key, M::first(item)),
        }
    }
}

/// `items` grouped by key, keys in first-arrival order, each group's items in
/// arrival order.
pub fn coalesce<K: PartialEq, I>(items: impl IntoIterator<Item = (K, I)>) -> Vec<(K, Vec<I>)> {
    let mut groups = Vec::new();
    coalesce_into(items, &mut groups);
    groups
}

#[cfg(kani)]
#[path = "coalesce_proofs.rs"]
mod proofs;
