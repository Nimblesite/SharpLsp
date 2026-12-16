//! Unit tests for the fix-all command's progress ([FIXALL-LSP]).

use super::*;
use crate::code_actions::progress::cancel;

/// The editor's token carries the progress; cancelling it reaches the flow
/// only while it runs; the scope labels are the buttons. [FIXALL-LSP]
#[test]
fn progress_on_the_editors_token_is_cancellable_while_it_runs() {
    let host = &Host::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (sender, receiver) = crossbeam_channel::unbounded();
    let params = json!({"workDoneToken": "editor-1"});
    let progress = runtime.block_on(Progress::begin(
        host,
        &sender,
        &params,
        "Fix all: Remove unused open",
        "Computing the fix",
    ));
    assert!(
        !cancel(host, &json!({"token": "someone-else"})),
        "a foreign token cancels nothing"
    );
    assert!(!progress.cancel().is_cancelled());
    assert!(cancel(host, &json!({"token": "editor-1"})));
    assert!(
        progress.cancel().is_cancelled(),
        "the flow sees the cancellation"
    );
    progress.end(host, &sender);
    assert!(
        !cancel(host, &json!({"token": "editor-1"})),
        "an ended progress is gone"
    );
    let sent: Vec<Value> = receiver
        .try_iter()
        .filter_map(|m| match m {
            Message::Notification(n) => Some(n.params),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent.len(),
        2,
        "begin and end only, no token created: {sent:?}"
    );
    assert_eq!(sent[0]["token"], "editor-1");
    assert_eq!(sent[0]["value"]["title"], "Fix all: Remove unused open");
    assert_eq!(sent[0]["value"]["cancellable"], true);
    assert_eq!(sent[1]["value"]["kind"], "end");
    assert_eq!(capitalized("solution"), "Solution");
    assert_eq!(capitalized(""), "");
}
