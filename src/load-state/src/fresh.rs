//! When a cached answer may be served: only while the input it was computed
//! from still exists with the stamp it had. [PERF-PROGRESSIVE-LOAD]

/// Whether an answer computed from an input stamped `stored` still holds for
/// the input as it is `now` (`None` once the input is gone).
pub fn fresh<S: PartialEq>(stored: &S, now: Option<&S>) -> bool {
    now.is_some_and(|now| now == stored)
}
