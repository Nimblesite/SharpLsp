//! When a cached answer may be served: only while the input it was computed
//! from still exists with the stamp it had. Kani proves a gone or changed input
//! is never answered from the cache. [PERF-PROGRESSIVE-LOAD]

/// Whether an answer computed from an input stamped `stored` still holds for
/// the input as it is `now` (`None` once the input is gone).
pub fn fresh<S: PartialEq>(stored: &S, now: Option<&S>) -> bool {
    now.is_some_and(|now| now == stored)
}

#[cfg(kani)]
mod proofs {
    use super::fresh;

    /// Served exactly when the input exists with the stamp the answer came from.
    #[kani::proof]
    fn a_gone_or_changed_input_is_never_served_from_the_cache() {
        let stored: u64 = kani::any();
        let now: Option<u64> = kani::any();
        let served = fresh(&stored, now.as_ref());
        assert!(served == (now == Some(stored)));
        if now.is_none() {
            assert!(!served, "a deleted input is re-read, never served");
        }
    }
}
