//! Kani proofs of [`super::coalesce_into`] over every burst of three requests
//! drawn from two keys, on the fixed two-slot table; members are a bitmask of
//! request ids, in arrival order. [PERF-PROGRESSIVE-LOAD]

use super::{Members, coalesce_into};
use crate::table::{Pair, Table};

/// Request ids as bits; `last` is the latest id added, to check order.
#[derive(Debug)]
struct Mask {
    bits: u8,
    last: usize,
    ordered: bool,
}

impl Members<usize> for Mask {
    fn first(item: usize) -> Self {
        Self {
            bits: 1 << item,
            last: item,
            ordered: true,
        }
    }

    fn join(&mut self, item: usize) {
        self.ordered &= item > self.last;
        self.bits |= 1 << item;
        self.last = item;
    }
}

/// Every request is answered exactly once, by the group of its own key; keys
/// are distinct; members keep arrival order; one group per distinct key.
#[kani::proof]
#[kani::unwind(4)]
fn every_queued_request_is_answered_once_by_its_own_key() {
    let keys: [bool; 3] = kani::any();
    let mut groups: Pair<bool, Mask> = Pair::new();
    coalesce_into((0..3).map(|id| (keys[id], id)), &mut groups);
    let mut answered = 0u8;
    for index in 0..groups.count() {
        let Some((key, members)) = groups.entry(index) else {
            panic!("a counted group exists");
        };
        assert!(members.bits != 0, "no empty group");
        assert!(answered & members.bits == 0, "no request in two groups");
        answered |= members.bits;
        assert!(members.ordered, "arrival order kept");
        for id in 0..3 {
            if members.bits & (1 << id) != 0 {
                assert!(keys[id] == *key, "answered by its own key's walk");
            }
        }
    }
    assert!(answered == 0b111, "every request answered");
    let distinct = usize::from(keys.contains(&true)) + usize::from(keys.contains(&false));
    assert!(groups.count() == distinct, "one walk per distinct key");
    if groups.count() == 2 {
        let (first, second) = (groups.entry(0).map(|g| g.0), groups.entry(1).map(|g| g.0));
        assert!(first != second, "distinct keys");
    }
}
