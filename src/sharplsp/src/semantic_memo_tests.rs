//! The semantic memo answers a repeat without the compiler and asks again
//! whenever an input moved. [DEFINITION-CACHE] [REFERENCES-SALSA] [HOVER-CACHING]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::{Key, Memo};

/// A question at `line` of one document under `method`.
fn key(method: &'static str, line: u32) -> Key {
    Key {
        uri: "file:///memo/Program.cs".to_owned(),
        method,
        line,
        character: 3,
    }
}

/// Ask `memo`, counting compiler round trips in `asked`.
fn ask(
    memo: &Memo,
    key: &Key,
    version: i32,
    asked: &Arc<AtomicUsize>,
    value: Value,
    settled: bool,
) -> (Value, bool) {
    let counter = Arc::clone(asked);
    memo.answer(
        key,
        version,
        Box::new(move || {
            let _ = counter.fetch_add(1, Ordering::SeqCst);
            Ok((value, settled))
        }),
    )
    .unwrap_or((Value::Null, false))
}

#[test]
fn a_repeat_is_answered_by_the_memo_until_an_input_moves() {
    let (memo, asked) = (Memo::default(), Arc::new(AtomicUsize::new(0)));
    let definition = key("textDocument/definition", 2);
    let first = ask(&memo, &definition, 1, &asked, json!({"line": 9}), true);
    assert_eq!(
        first,
        (json!({"line": 9}), false),
        "a miss asks the compiler"
    );
    let repeat = ask(&memo, &definition, 1, &asked, json!("unused"), true);
    assert_eq!(repeat, (json!({"line": 9}), true), "the repeat is a hit");
    assert_eq!(asked.load(Ordering::SeqCst), 1, "one round trip so far");

    // The same position under another method is another question.
    let hover = key("textDocument/hover", 2);
    let other = ask(&memo, &hover, 1, &asked, json!("hover"), true);
    assert_eq!(other, (json!("hover"), false));
    assert_eq!(asked.load(Ordering::SeqCst), 2);

    // A new document version asks again, and the new answer replaces the old.
    let edited = ask(&memo, &definition, 2, &asked, json!({"line": 10}), true);
    assert_eq!(edited, (json!({"line": 10}), false));
    let edited_repeat = ask(&memo, &definition, 2, &asked, json!("unused"), true);
    assert_eq!(edited_repeat, (json!({"line": 10}), true));
    assert_eq!(asked.load(Ordering::SeqCst), 3);

    // An edit anywhere else moves the generation: every answer is asked again.
    memo.invalidate();
    let after = ask(&memo, &definition, 2, &asked, json!({"line": 11}), true);
    assert_eq!(after, (json!({"line": 11}), false));
    let hover_after = ask(&memo, &hover, 1, &asked, json!("hover 2"), true);
    assert_eq!(hover_after, (json!("hover 2"), false));
    assert_eq!(asked.load(Ordering::SeqCst), 5);
}

#[test]
fn empty_unsettled_and_failed_answers_are_asked_again() {
    let (memo, asked) = (Memo::default(), Arc::new(AtomicUsize::new(0)));
    let references = key("textDocument/references:decl", 4);
    // [GitHub #110] An empty list may mean the workspace is still loading.
    for empty in [json!([]), Value::Null] {
        let answer = ask(&memo, &references, 1, &asked, empty.clone(), true);
        assert_eq!(answer, (empty, false));
    }
    assert_eq!(
        asked.load(Ordering::SeqCst),
        2,
        "empty answers are not kept"
    );

    // [DEFINITION-CROSSLANG-IDENTITY] An unsettled answer is returned, not kept.
    let unsettled = ask(&memo, &references, 1, &asked, json!(["decompiled"]), false);
    assert_eq!(unsettled, (json!(["decompiled"]), false));
    let settled = ask(&memo, &references, 1, &asked, json!(["source"]), true);
    assert_eq!(settled, (json!(["source"]), false), "asked again");
    let kept = ask(&memo, &references, 1, &asked, json!("unused"), true);
    assert_eq!(
        kept,
        (json!(["source"]), true),
        "the settled answer is kept"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 4);

    // A failed round trip reaches the caller and is never replayed.
    let failing = key("textDocument/documentHighlight", 6);
    let failure = memo.answer(&failing, 1, Box::new(|| anyhow::bail!("bad params")));
    assert_eq!(
        failure.err().map(|error| error.to_string()),
        Some("bad params".to_owned())
    );
    let retried = ask(&memo, &failing, 1, &asked, json!([1]), true);
    assert_eq!(retried, (json!([1]), false), "the failure was not memoized");
}

#[test]
fn releasing_drops_every_answer_and_input() {
    let (memo, asked) = (Memo::default(), Arc::new(AtomicUsize::new(0)));
    let keys: Vec<Key> = (0..8).map(|line| key("textDocument/hover", line)).collect();
    for each in &keys {
        drop(ask(&memo, each, 1, &asked, json!("hover"), true));
    }
    assert_eq!(memo.held(), 8);
    let before = memo.generation();
    memo.release();
    assert_eq!(memo.held(), 0, "closing releases inputs");
    assert!(memo.generation() > before, "and moves the generation");
    let again = ask(
        &memo,
        &key("textDocument/hover", 0),
        1,
        &asked,
        json!("fresh"),
        true,
    );
    assert_eq!(again, (json!("fresh"), false), "nothing survives a release");
    assert_eq!(asked.load(Ordering::SeqCst), 9);
}

#[test]
fn the_question_table_is_bounded() {
    let (memo, asked) = (Memo::default(), Arc::new(AtomicUsize::new(0)));
    for line in 0..u32::try_from(super::QUESTION_LIMIT).unwrap_or(u32::MAX) {
        drop(ask(
            &memo,
            &key("textDocument/hover", line),
            1,
            &asked,
            json!("h"),
            true,
        ));
    }
    assert_eq!(memo.held(), super::QUESTION_LIMIT);
    drop(ask(
        &memo,
        &key("textDocument/hover", 1),
        1,
        &asked,
        json!("h"),
        true,
    ));
    assert_eq!(memo.held(), 1, "the table was replaced");
}

#[test]
fn a_memo_hit_answers_in_under_a_millisecond() {
    // [DEFINITION-PERFORMANCE] [REFERENCES-PERFORMANCE] A realistic answer:
    // five hundred reference locations, asked a thousand times.
    let (memo, asked) = (Memo::default(), Arc::new(AtomicUsize::new(0)));
    let locations: Vec<Value> = (0..500)
        .map(|line| json!({"uri": "file:///memo/Program.cs", "range": {"start": {"line": line, "character": 4}, "end": {"line": line, "character": 12}}}))
        .collect();
    let references = key("textDocument/references:decl", 7);
    let first = ask(&memo, &references, 1, &asked, Value::Array(locations), true);
    assert!(!first.1, "the first question asks the compiler");
    let mut times: Vec<std::time::Duration> = (0..1000)
        .map(|_| {
            let started = std::time::Instant::now();
            let repeat = ask(&memo, &references, 1, &asked, Value::Null, true);
            let elapsed = started.elapsed();
            assert!(repeat.1, "every repeat is a hit");
            assert_eq!(repeat.0.as_array().map(Vec::len), Some(500));
            elapsed
        })
        .collect();
    times.sort();
    let median = times
        .get(times.len().midpoint(0))
        .copied()
        .unwrap_or_default();
    assert!(
        median < std::time::Duration::from_millis(1),
        "a memo hit took {median:?}"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1, "one compiler round trip");
}

/// A slow or frozen compiler answering one question must never hold the memo
/// lock and block another language's hover, definition, memo hits or release (#237).
#[test]
fn concurrent_questions_do_not_block_each_other_while_asking_compilers() {
    use std::sync::mpsc;
    use std::time::Duration;

    let memo = Arc::new(Memo::default());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    // Thread 1 simulates a frozen C# find-references waiting on Roslyn.
    let csharp_memo = Arc::clone(&memo);
    let cs_key = Key {
        uri: "file:///memo/Program.cs".to_owned(),
        method: "textDocument/references:decl",
        line: 5,
        character: 4,
    };
    let cs_thread = std::thread::spawn(move || {
        csharp_memo.answer(
            &cs_key,
            1,
            Box::new(move || {
                let _entered = entered_tx.send(());
                let _released = release_rx.recv_timeout(Duration::from_secs(5));
                Ok((json!([{"uri": "file:///memo/Program.cs"}]), true))
            }),
        )
    });

    assert!(
        entered_rx.recv_timeout(Duration::from_secs(2)).is_ok(),
        "C# request entered its compiler round trip"
    );

    // While C# is blocked in its compiler, F# hover and definition must answer promptly.
    let fs_hover = Key {
        uri: "file:///memo/Library.fs".to_owned(),
        method: "textDocument/hover",
        line: 2,
        character: 4,
    };
    let fs_def = Key {
        uri: "file:///memo/Library.fs".to_owned(),
        method: "textDocument/definition",
        line: 2,
        character: 4,
    };
    let (done_tx, done_rx) = mpsc::channel();
    let fsharp_memo = Arc::clone(&memo);
    let fs_thread = std::thread::spawn(move || {
        let asked = Arc::new(AtomicUsize::new(0));
        let hover1 = ask(
            &fsharp_memo,
            &fs_hover,
            1,
            &asked,
            json!({"contents": "int"}),
            true,
        );
        let hover2 = ask(&fsharp_memo, &fs_hover, 1, &asked, json!("unused"), true);
        let def1 = ask(&fsharp_memo, &fs_def, 1, &asked, json!([{"line": 2}]), true);
        drop(done_tx.send((hover1, hover2, def1, asked.load(Ordering::SeqCst))));
    });

    let fs_result = done_rx.recv_timeout(Duration::from_secs(2));
    // Always unblock C# before asserting so the test never hangs on failure.
    let _unblocked = release_tx.send(());
    let cs_result = cs_thread.join().expect("C# thread joined");
    drop(fs_thread.join());

    let (hover1, hover2, def1, calls) =
        fs_result.expect("F# hover/definition must not wait on a busy C# compiler (#237)");
    assert_eq!(hover1, (json!({"contents": "int"}), false));
    assert_eq!(
        hover2,
        (json!({"contents": "int"}), true),
        "memo hit while C# busy"
    );
    assert_eq!(def1, (json!([{"line": 2}]), false));
    assert_eq!(calls, 2, "two misses and one hit");
    assert!(
        cs_result.is_ok(),
        "C# request still completed: {cs_result:?}"
    );
}

/// An invalidation while a compiler call is in flight must prevent that stale
/// answer from being stored under the newer generation (#237).
#[test]
fn in_flight_answer_is_not_memoized_after_invalidation() {
    use std::sync::mpsc;
    use std::time::Duration;

    let memo = Arc::new(Memo::default());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let k = key("textDocument/hover", 3);

    let memo_bg = Arc::clone(&memo);
    let k_bg = k.clone();
    let bg = std::thread::spawn(move || {
        memo_bg.answer(
            &k_bg,
            1,
            Box::new(move || {
                let _entered = entered_tx.send(());
                let _released = release_rx.recv_timeout(Duration::from_secs(5));
                Ok((json!("stale"), true))
            }),
        )
    });

    assert!(entered_rx.recv_timeout(Duration::from_secs(2)).is_ok());
    memo.invalidate();
    let _unblocked = release_tx.send(());
    let stale = bg
        .join()
        .expect("bg joined")
        .expect("stale answer returned");
    assert_eq!(stale, (json!("stale"), false));

    let asked = Arc::new(AtomicUsize::new(0));
    let fresh = ask(&memo, &k, 1, &asked, json!("fresh"), true);
    assert_eq!(
        fresh,
        (json!("fresh"), false),
        "stale answer was not memoized"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}
