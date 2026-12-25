//! The storage that [`crate::pending`] and [`crate::coalesce`] run on: a
//! growable `Vec`. [PERF-PROGRESSIVE-LOAD]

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
