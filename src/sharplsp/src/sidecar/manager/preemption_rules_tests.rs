//! Which requests yield the explorer read-ahead. [PERF-PROGRESSIVE-LOAD]
use super::preemption::{READ_AHEAD, preempts};
use super::warm_up::WARM_UP;

#[test]
fn every_request_waiting_on_the_load_preempts_the_read_ahead() {
    for method in [
        "workspace/diagnostics",
        "workspace/diagnostics/project",
        "textDocument/hover",
        "textDocument/codeLens",
        "textDocument/rename",
        "textDocument/didChange",
        "workspace/open",
    ] {
        assert!(
            preempts(method, READ_AHEAD),
            "{method} must preempt the read-ahead"
        );
    }
}

#[test]
fn the_read_ahead_never_preempts_itself_or_load_free_work() {
    for method in [
        READ_AHEAD,
        WARM_UP,
        "workspace/diagnostics/documents",
        "solution/read",
        "project/compileItems",
        "textDocument/documentSymbols",
        "ping",
        "analyzers/configure",
        "diagnostics/configure",
    ] {
        assert!(
            !preempts(method, READ_AHEAD),
            "{method} must not preempt the read-ahead"
        );
    }
}

#[test]
fn the_read_ahead_never_preempts_other_background_work() {
    for background in [WARM_UP, "textDocument/codeLens", "workspace/diagnostics"] {
        assert!(
            !preempts(READ_AHEAD, background),
            "read-ahead preempted {background}"
        );
    }
    assert!(preempts("textDocument/hover", WARM_UP));
    assert!(preempts("textDocument/hover", "textDocument/codeLens"));
    assert!(preempts("textDocument/hover", "workspace/diagnostics"));
}

/// Open-document diagnostics (`workspace/diagnostics`) must preempt background
/// code lenses so a re-requested lens never stalls post-edit squiggles, while
/// code lenses and background project scans never preempt each other or
/// document diagnostics (strict asymmetry, zero livelock). (#692)
#[test]
fn document_diagnostics_preempt_code_lens_without_mutual_preemption() {
    assert!(preempts("workspace/diagnostics", "textDocument/codeLens"));
    assert!(!preempts("textDocument/codeLens", "workspace/diagnostics"));
    assert!(!preempts(
        "workspace/diagnostics/project",
        "textDocument/codeLens"
    ));
    assert!(!preempts(
        "textDocument/codeLens",
        "workspace/diagnostics/project"
    ));
    assert!(!preempts("workspace/diagnostics", "workspace/diagnostics"));
    assert!(!preempts("textDocument/codeLens", "textDocument/codeLens"));
}
