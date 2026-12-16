//! [SHARPLSP-ARCHITECTURE-STATE]: a change is seen at once, awaited by whoever needs it,
//! and belongs to one signal alone.

use std::sync::Arc;
use std::time::Duration;

use super::Signal;

#[test]
fn a_change_is_read_back_and_never_reaches_another_signal() {
    let (first, second) = (Signal::new(1_u64), Signal::<u64>::default());
    assert_eq!(
        first.update(|value| {
            *value += 4;
            *value * 2
        }),
        10
    );
    assert_eq!((first.get(), second.get()), (5, 0));
    assert_eq!(first.set(9), 5, "set answers the value it replaced");
    assert_eq!(first.advance(), 10);
    assert_eq!(first.read(|value| value + 1), 11);
    assert_eq!(second.get(), 0);
    let full = Signal::new(u64::MAX);
    assert_eq!(full.advance(), 0, "a counter wraps, never panics");
}

#[test]
fn waiting_ends_at_the_change_that_settles_it_and_at_no_other() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap();
    let signal = Arc::new(Signal::<Vec<u64>>::default());
    runtime.block_on(signal.until(|| true));
    let waiting = {
        let signal = Arc::clone(&signal);
        runtime.spawn(async move {
            signal.until(|| signal.read(|held| held.contains(&2))).await;
        })
    };
    signal.update(|held| held.push(1));
    std::thread::sleep(Duration::from_millis(20));
    assert!(!waiting.is_finished(), "the first change settles nothing");
    signal.update(|held| held.push(2));
    runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), waiting).await })
        .unwrap()
        .unwrap();
    assert_eq!(signal.get(), [1, 2]);
}

#[test]
fn a_change_that_panics_leaves_the_signal_usable() {
    let signal = Signal::new(vec![1]);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        signal.update(|held| {
            held.push(2);
            assert!(held.is_empty(), "refused");
        });
    }));
    assert!(outcome.is_err());
    assert_eq!(signal.get(), [1, 2]);
    signal.update(|held| held.push(3));
    assert_eq!(signal.read(Vec::len), 3);
}
