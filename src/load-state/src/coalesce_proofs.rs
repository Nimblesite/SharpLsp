//! Kani proofs of [`super::coalesce`] over every batch of up to `BATCH`
//! requests drawn from two keys: every split of a burst into "same ask" and
//! "different ask". [PERF-PROGRESSIVE-LOAD]

use super::coalesce;

/// Requests per explored batch.
const BATCH: usize = 3;

/// Every request is answered exactly once, by the group of its own key; keys
/// are distinct; groups keep arrival order; no group is empty; one group per
/// distinct key.
#[kani::proof]
#[kani::unwind(4)]
fn every_queued_request_is_answered_once_by_its_own_key() {
    let keys: [bool; BATCH] = kani::any();
    let groups = coalesce((0..BATCH).map(|id| (keys[id], id)));
    let mut answered = [0usize; BATCH];
    let mut seen = [false; 2];
    for (key, ids) in &groups {
        assert!(!ids.is_empty(), "no empty group");
        assert!(!seen[usize::from(*key)], "distinct keys");
        seen[usize::from(*key)] = true;
        let mut last: Option<usize> = None;
        for id in ids {
            assert_eq!(keys[*id], *key, "answered by its own key's walk");
            assert!(last.is_none_or(|last| last < *id), "arrival order kept");
            last = Some(*id);
            answered[*id] += 1;
        }
    }
    assert!(
        answered.iter().all(|times| *times == 1),
        "each request answered once"
    );
    let distinct = usize::from(keys.contains(&true)) + usize::from(keys.contains(&false));
    assert_eq!(groups.len(), distinct, "one walk per distinct key");
}
