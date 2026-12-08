//! Kani proofs of [`super::coalesce`] over every batch of up to `BATCH`
//! requests drawn from two keys: every split of a burst into "same ask" and
//! "different ask". [PERF-PROGRESSIVE-LOAD]

use super::coalesce;

/// Requests per explored batch.
const BATCH: usize = 4;

/// Every request is answered exactly once, by the group of its own key; keys
/// are distinct; groups keep arrival order; no group is empty; one group per
/// distinct key.
#[kani::proof]
#[kani::unwind(6)]
fn every_queued_request_is_answered_once_by_its_own_key() {
    let len: usize = kani::any_where(|n: &usize| *n <= BATCH);
    let keys: [bool; BATCH] = kani::any();
    let groups = coalesce((0..len).map(|id| (keys[id], id)));
    let mut answered = [0usize; BATCH];
    let mut previous_key: Option<bool> = None;
    for (key, ids) in &groups {
        assert!(!ids.is_empty(), "no empty group");
        assert!(previous_key != Some(*key), "distinct keys");
        previous_key = Some(*key);
        let mut last: Option<usize> = None;
        for id in ids {
            assert!(*id < len, "only queued requests are answered");
            assert_eq!(keys[*id], *key, "answered by its own key's walk");
            assert!(last.is_none_or(|last| last < *id), "arrival order kept");
            last = Some(*id);
            answered[*id] += 1;
        }
    }
    for (id, times) in answered.iter().enumerate() {
        assert_eq!(
            *times,
            usize::from(id < len),
            "each request answered exactly once"
        );
    }
    let distinct =
        usize::from((0..len).any(|id| keys[id])) + usize::from((0..len).any(|id| !keys[id]));
    assert_eq!(groups.len(), distinct, "one walk per distinct key");
}
