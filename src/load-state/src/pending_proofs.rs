//! Kani proofs of the read-ahead pending count over every interleaving of
//! `STEPS` announces and settles of two solutions. Trip counts are fixed and
//! each step's choice is nondeterministic, so every sequence is explored.
//! [PERF-PROGRESSIVE-LOAD]

use super::{Pending, announce, count, settle};

/// Operations explored per proof.
const STEPS: usize = 4;

/// Any interleaving of announces and settles of two solutions: the count of
/// each always equals announces minus settles (floored at zero), no key is
/// listed twice, no entry sits at zero.
#[kani::proof]
#[kani::unwind(5)]
fn the_count_follows_every_interleaving_of_announces_and_settles() {
    let mut pending: Pending<bool> = Vec::with_capacity(2);
    let mut model = [0usize; 2];
    for _ in 0..STEPS {
        let key: bool = kani::any();
        let slot = &mut model[usize::from(key)];
        if kani::any() {
            announce(&mut pending, key);
            *slot += 1;
        } else {
            settle(&mut pending, &key);
            *slot = slot.saturating_sub(1);
        }
        assert_eq!(count(&pending, &false), model[0]);
        assert_eq!(count(&pending, &true), model[1]);
        assert!(pending.len() <= 2, "one entry per solution");
        assert!(
            pending.iter().all(|(_, count)| *count > 0),
            "no entry at zero"
        );
        if pending.len() == 2 {
            assert!(pending[0].0 != pending[1].0, "no key listed twice");
        }
    }
}

/// Every announced read-ahead settling brings its solution back to zero, and a
/// settle with nothing pending never underflows or disturbs another solution.
#[kani::proof]
#[kani::unwind(4)]
fn settling_everything_announced_reaches_zero_without_touching_others() {
    let mut pending: Pending<bool> = Vec::with_capacity(2);
    let (mut announced, mut other) = (0usize, 0usize);
    for _ in 0..2 {
        if kani::any() {
            announce(&mut pending, false);
            announced += 1;
        }
        if kani::any() {
            announce(&mut pending, true);
            other += 1;
        }
    }
    for _ in 0..2 {
        if count(&pending, &false) > 0 {
            settle(&mut pending, &false);
            announced -= 1;
        }
    }
    assert_eq!(announced, 0, "two settles drain up to two announces");
    assert_eq!(count(&pending, &false), 0);
    settle(&mut pending, &false);
    assert_eq!(
        count(&pending, &false),
        0,
        "an extra settle never underflows"
    );
    assert_eq!(
        count(&pending, &true),
        other,
        "the other solution is untouched"
    );
}
