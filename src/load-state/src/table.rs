//! The storage the load bookkeeping runs on: a growable `Vec` in the host, a
//! fixed two-slot table in the Kani proofs. The algorithms in [`crate::pending`]
//! and [`crate::coalesce`] are written once against this trait, so Kani proves
//! the exact code the host runs while CBMC never models heap allocation.
//! [PERF-PROGRESSIVE-LOAD]

/// An ordered table of `(key, value)` entries.
pub trait Table<K, V> {
    /// The entry at `index`, while there is one.
    fn entry(&self, index: usize) -> Option<&(K, V)>;
    /// The entry at `index`, mutably.
    fn entry_mut(&mut self, index: usize) -> Option<&mut (K, V)>;
    /// Add an entry at the end.
    fn append(&mut self, key: K, value: V);
    /// Remove the entry at `index`, moving the last entry into its place.
    fn remove(&mut self, index: usize);
    /// How many entries there are.
    fn count(&self) -> usize;
}

impl<K, V> Table<K, V> for Vec<(K, V)> {
    fn entry(&self, index: usize) -> Option<&(K, V)> {
        self.get(index)
    }

    fn entry_mut(&mut self, index: usize) -> Option<&mut (K, V)> {
        self.get_mut(index)
    }

    fn append(&mut self, key: K, value: V) {
        self.push((key, value));
    }

    fn remove(&mut self, index: usize) {
        if index < self.len() {
            drop(self.swap_remove(index));
        }
    }

    fn count(&self) -> usize {
        self.len()
    }
}

/// Where `key` sits in `table`, scanning in order.
pub fn position<K: PartialEq, V>(table: &impl Table<K, V>, key: &K) -> Option<usize> {
    let mut index = 0;
    while let Some((held, _)) = table.entry(index) {
        if held == key {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// A fixed two-slot table, the storage Kani proves the algorithms on.
#[cfg(kani)]
#[derive(Debug)]
pub struct Pair<K, V> {
    /// The entries, filled from the front.
    slots: [Option<(K, V)>; 2],
    /// How many slots are filled.
    filled: usize,
}

#[cfg(kani)]
impl<K, V> Pair<K, V> {
    /// An empty table.
    pub const fn new() -> Self {
        Self {
            slots: [None, None],
            filled: 0,
        }
    }
}

#[cfg(kani)]
impl<K, V> Table<K, V> for Pair<K, V> {
    fn entry(&self, index: usize) -> Option<&(K, V)> {
        if index < self.filled {
            self.slots.get(index)?.as_ref()
        } else {
            None
        }
    }

    fn entry_mut(&mut self, index: usize) -> Option<&mut (K, V)> {
        if index < self.filled {
            self.slots.get_mut(index)?.as_mut()
        } else {
            None
        }
    }

    fn append(&mut self, key: K, value: V) {
        assert!(self.filled < 2, "the proofs never hold more than two keys");
        self.slots[self.filled] = Some((key, value));
        self.filled += 1;
    }

    fn remove(&mut self, index: usize) {
        if index < self.filled {
            self.filled -= 1;
            self.slots.swap(index, self.filled);
            self.slots[self.filled] = None;
        }
    }

    fn count(&self) -> usize {
        self.filled
    }
}
