//! Kani proofs of the read-ahead pending count over every interleaving of up to
//! `STEPS` announces and settles of two solutions. [PERF-PROGRESSIVE-LOAD]

use super::{Pending, announce, count, settle};

/// Operations explored per proof.
const STEPS: usize = 4;

/// A reference count per key, the model `pending` must agree with.
fn model_step(model: &mut [usize; 2], key: u8, add: bool) {
    let slot = &mut model[usize::from(key)];
    *slot = if add {
        *slot + 1
    } else {
        slot.saturating_sub(1)
    };
}

/// Any interleaving of announces and settles of two solutions: the count of
/// each always equals announces minus settles (floored at zero), no key is
/// listed twice, no entry sits at zero, and a key is pending exactly when its
/// count is positive.
#[kani::proof]
#[kani::unwind(6)]
fn the_count_follows_every_interleaving_of_announces_and_settles() {
    let mut pending: Pending<u8> = Vec::new();
    let mut model = [0usize; 2];
    for _ in 0..STEPS {
        let key: u8 = kani::any_where(|key: &u8| *key < 2);
        let add: bool = kani::any();
        if add {
            announce(&mut pending, key);
        } else {
            settle(&mut pending, &key);
        }
        model_step(&mut model, key, add);
        for key in 0..2u8 {
            assert_eq!(count(&pending, &key), model[usize::from(key)]);
        }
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
#[kani::unwind(6)]
fn settling_everything_announced_reaches_zero_without_touching_others() {
    let mut pending: Pending<u8> = Vec::new();
    let announced: usize = kani::any_where(|n: &usize| *n <= 2);
    let other: usize = kani::any_where(|n: &usize| *n <= 2);
    for _ in 0..announced {
        announce(&mut pending, 0);
    }
    for _ in 0..other {
        announce(&mut pending, 1);
    }
    for _ in 0..announced {
        assert!(
            count(&pending, &0) > 0,
            "still pending until the last settle"
        );
        settle(&mut pending, &0);
    }
    assert_eq!(count(&pending, &0), 0);
    settle(&mut pending, &0);
    assert_eq!(count(&pending, &0), 0, "an extra settle never underflows");
    assert_eq!(
        count(&pending, &1),
        other,
        "the other solution is untouched"
    );
}
