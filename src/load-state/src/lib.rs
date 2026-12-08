//! `SharpLsp`'s solution-load bookkeeping: pure, dependency-free and proved with
//! Kani (`make kani`). The host's explorer cache counts pending read-aheads with
//! [`pending`], its explorer worker answers queued requests with [`coalesce`],
//! and cached answers are served only while [`fresh`] holds.
//! Implements [PERF-PROGRESSIVE-LOAD].

pub mod coalesce;
pub mod fresh;
pub mod pending;
pub mod table;

#[cfg(test)]
mod tests {
    use super::coalesce::coalesce;
    use super::fresh::fresh;
    use super::pending::{Pending, announce, count, settle};

    #[test]
    fn pending_counts_each_solution_and_never_underflows() {
        let mut pending: Pending<&str> = Vec::new();
        assert_eq!(count(&pending, &"a"), 0);
        announce(&mut pending, "a");
        announce(&mut pending, "a");
        announce(&mut pending, "b");
        assert_eq!((count(&pending, &"a"), count(&pending, &"b")), (2, 1));
        assert_eq!(pending.len(), 2, "one entry per solution");
        settle(&mut pending, &"a");
        settle(&mut pending, &"b");
        assert_eq!((count(&pending, &"a"), count(&pending, &"b")), (1, 0));
        assert_eq!(
            pending,
            vec![("a", 1)],
            "a settled solution leaves no entry"
        );
        settle(&mut pending, &"a");
        settle(&mut pending, &"a");
        settle(&mut pending, &"never");
        assert!(
            pending.is_empty(),
            "extra settles never underflow: {pending:?}"
        );
    }

    #[test]
    fn coalesce_groups_by_key_in_arrival_order() {
        let groups = coalesce([("t", 1), ("p", 2), ("t", 3), ("q", 4), ("p", 5)]);
        assert_eq!(
            groups,
            vec![("t", vec![1, 3]), ("p", vec![2, 5]), ("q", vec![4])]
        );
        assert_eq!(coalesce(Vec::<(u8, u8)>::new()), Vec::new());
        assert_eq!(coalesce([(7, 'x')]), vec![(7, vec!['x'])]);
    }

    #[test]
    fn fresh_serves_only_an_unchanged_existing_input() {
        assert!(fresh(&3, Some(&3)));
        assert!(!fresh(&3, Some(&4)), "a changed input is re-read");
        assert!(!fresh(&3, None), "a deleted input is re-read");
    }
}
