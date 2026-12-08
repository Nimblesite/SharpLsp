//! Kani proofs of the read-ahead pending count, on the fixed two-slot table.
//! [PERF-PROGRESSIVE-LOAD]

use super::{announce, count, settle};
use crate::table::{Pair, Table};

/// Any interleaving of four announces and settles of two solutions: the
/// count of each equals announces minus settles (floored at zero), no key is
/// listed twice, and no entry sits at zero.
#[kani::proof]
#[kani::unwind(5)]
fn the_count_follows_every_interleaving_of_announces_and_settles() {
    let mut pending: Pair<bool, usize> = Pair::new();
    let mut model = [0usize; 2];
    for _ in 0..4 {
        let key: bool = kani::any();
        let slot = &mut model[usize::from(key)];
        if kani::any() {
            announce(&mut pending, key);
            *slot += 1;
        } else {
            settle(&mut pending, &key);
            *slot = slot.saturating_sub(1);
        }
        assert!(
            count(&pending, &false) == model[0],
            "false: announces minus settles"
        );
        assert!(
            count(&pending, &true) == model[1],
            "true: announces minus settles"
        );
        let entries = pending.count();
        assert!(
            entries == usize::from(model[0] > 0) + usize::from(model[1] > 0),
            "one entry per pending solution"
        );
        for index in 0..entries {
            assert!(
                pending.entry(index).is_some_and(|(_, n)| *n > 0),
                "no entry at zero"
            );
        }
    }
}

/// A solution announced twice is still pending after one settle and drained by
/// the second; a further settle never underflows; the other solution is
/// untouched throughout.
#[kani::proof]
#[kani::unwind(4)]
fn settling_everything_announced_reaches_zero_without_touching_others() {
    let mut pending: Pair<bool, usize> = Pair::new();
    let other: bool = kani::any();
    if other {
        announce(&mut pending, true);
    }
    announce(&mut pending, false);
    announce(&mut pending, false);
    settle(&mut pending, &false);
    assert!(
        count(&pending, &false) == 1,
        "still pending until the last settle"
    );
    settle(&mut pending, &false);
    assert!(count(&pending, &false) == 0, "drained by the last settle");
    settle(&mut pending, &false);
    assert!(
        count(&pending, &false) == 0,
        "an extra settle never underflows"
    );
    assert!(
        count(&pending, &true) == usize::from(other),
        "the other solution is untouched"
    );
}
