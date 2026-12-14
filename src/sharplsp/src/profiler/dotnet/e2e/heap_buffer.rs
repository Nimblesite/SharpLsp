//! The buffer a heap snapshot captures with, end to end: the real engine
//! against the real, ever-growing `HotLeakApp` heap. Tests
//! [PROFILER-SHARED-LIBRARY-ENGINE-HEAP].
//!
//! The runtime reports the whole heap in one burst. A buffer the burst
//! overflows drops events, and a graph missing edges misreports what is live,
//! so the engine captures again with twice the buffer until nothing is
//! dropped; only a ceiling it may not pass refuses the heap. A fixed buffer
//! refused every large heap outright, and the editor had nothing to show.

use std::path::PathBuf;
use std::process::Command;

use super::support::{Fixture, call, engine, memory_count_exceed, service};
use lsp_profiler::wire::methods;
use serde_json::{Value, json};

const FIXTURE: &str = "HotLeakApp";
const FIXTURE_TYPE: &str = "HotLeakApp.LeakedPayload";
/// Payloads whose burst neither a 1 MB nor a 2 MB capture buffer can hold:
/// each payload is at least three objects (the record, its 1 KiB `Data` and
/// its `Label`) at about 60 event bytes an object, so 20 000 payloads is a
/// burst of roughly 3.6 MB before the rest of the heap is counted.
const HEAP_BURST_PAYLOADS: i64 = 20_000;
/// The first buffer when none is asked for, and the least a ceiling defaults to.
const FLOOR_MB: u64 = 1024;

/// A fixture whose heap already overflows a 2 MB buffer: it never stops
/// growing, so watch it through the service until it holds enough payloads.
async fn grown_fixture() -> Fixture {
    let fixture = Fixture::start(FIXTURE);
    let dir = tempfile::tempdir().expect("tempdir");
    let service = service(dir.path().to_path_buf());
    let params = json!({ "pid": fixture.pid });
    let started = call(&service, methods::MEMORY_START, params).await;
    let session = json!({ "memory_session_id": started["memory_session_id"] });
    memory_count_exceed(&service, &session, FIXTURE_TYPE, HEAP_BURST_PAYLOADS).await;
    drop(call(&service, methods::MEMORY_STOP, session).await);
    service.shutdown().await;
    fixture
}

/// One `snapshot` command: how it ended, and each capture it attempted.
struct Capture {
    code: Option<i32>,
    last: Value,
    /// The buffer of every capture attempted, in order, in MB.
    buffers: Vec<u64>,
    /// The events each of those captures dropped.
    lost: Vec<u64>,
    graph: PathBuf,
    _dir: tempfile::TempDir,
}

/// The number that follows `label` on an engine trace line naming it.
fn traced(trace: &str, label: &str) -> Vec<u64> {
    trace
        .lines()
        .filter_map(|line| line.split_once(label))
        .filter_map(|(_, rest)| rest.split([' ', ';']).next()?.parse().ok())
        .collect()
}

/// Ask the engine for one snapshot of `pid` with `flags`, tracing its captures.
fn capture(pid: u32, flags: &[&str]) -> Capture {
    let dir = tempfile::tempdir().expect("tempdir");
    let graph = dir.path().join("snapshot.heapgraph.json");
    let output = Command::new(engine())
        .arg("snapshot")
        .args(["--pid", &pid.to_string()])
        .arg("--graph")
        .arg(&graph)
        .args(flags)
        .env("LSP_PROFILER_ENGINE_TRACE", "1")
        .output()
        .expect("run the engine");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let trace = String::from_utf8_lossy(&output.stderr);
    let last = serde_json::from_str(stdout.lines().last().unwrap_or_default())
        .unwrap_or_else(|error| panic!("one protocol line expected ({error}): {stdout}"));
    Capture {
        code: output.status.code(),
        last,
        buffers: traced(&trace, "session started with a "),
        lost: traced(&trace, "lost="),
        graph,
        _dir: dir,
    }
}

/// The instances of the leaked payload a snapshot's summary reports.
fn payloads(snapshot: &Value) -> i64 {
    let types = snapshot["types"].as_array().expect("types");
    let own: Vec<&Value> = types
        .iter()
        .filter(|row| row["type_name"] == FIXTURE_TYPE)
        .collect();
    assert_eq!(own.len(), 1, "one row for the payload: {snapshot}");
    own[0]["count"].as_i64().expect("count")
}

/// A complete snapshot: the whole heap, its graph kept, nothing dropped by the
/// capture it was read from.
fn assert_complete(capture: &Capture, flags: &[&str]) -> i64 {
    let last = &capture.last;
    assert_eq!(capture.code, Some(0), "{flags:?}: {last}");
    assert_eq!(last["kind"], "snapshot", "{flags:?}: {last}");
    assert_eq!(
        capture.lost.last(),
        Some(&0),
        "{flags:?}: the kept capture dropped nothing"
    );
    assert_eq!(capture.lost.len(), capture.buffers.len(), "{flags:?}");
    let count = payloads(last);
    assert!(count > HEAP_BURST_PAYLOADS, "{flags:?}: {count} payloads");
    let objects = last["live_objects"].as_i64().expect("live objects");
    assert!(
        objects >= count * 3,
        "{flags:?}: {objects} objects hold {count} payloads"
    );
    let bytes = last["live_bytes"].as_i64().expect("live bytes");
    assert!(
        bytes >= count * 1024,
        "{flags:?}: each payload holds 1 KiB, {bytes} bytes"
    );
    assert_eq!(
        last["graph_path"],
        capture.graph.to_string_lossy().as_ref(),
        "{flags:?}"
    );
    let kept = std::fs::metadata(&capture.graph)
        .expect("the graph is kept")
        .len();
    assert!(kept > 0, "{flags:?}: the kept graph is not empty");
    count
}

/// A buffer the heap overflows is never the end of the snapshot: the engine
/// captures again with twice the buffer until nothing is dropped, and the
/// snapshot it answers with is the whole heap ([PROF-DOTNET-HEAP-CAPTURE]).
#[tokio::test(flavor = "multi_thread")]
async fn a_buffer_the_heap_overflows_grows_until_the_snapshot_is_complete() {
    let fixture = grown_fixture().await;
    let mut seen = HEAP_BURST_PAYLOADS;
    for first in ["1", "2"] {
        let flags = ["--buffer-mb", first];
        let grown = capture(fixture.pid, &flags);
        let count = assert_complete(&grown, &flags);
        assert!(
            count >= seen,
            "{flags:?}: the heap only grows, {count} after {seen}"
        );
        seen = count;
        let buffers = &grown.buffers;
        assert!(
            buffers.len() >= 2,
            "{flags:?}: the first buffer overflowed: {buffers:?}"
        );
        assert_eq!(buffers[0].to_string(), first, "{flags:?}: {buffers:?}");
        assert!(
            buffers.windows(2).all(|pair| pair[1] == pair[0] * 2),
            "{flags:?}: every repeat doubles the buffer: {buffers:?}"
        );
        let dropped = &grown.lost[..grown.lost.len() - 1];
        assert!(
            dropped.iter().all(|lost| *lost > 0),
            "{flags:?}: only a capture that dropped events is repeated: {dropped:?}"
        );
    }
}

/// Asked for no buffer, the engine sizes it from the target and the machine:
/// a small heap is captured once, in the floor buffer, whatever ceiling at or
/// above it is allowed ([PROF-DOTNET-HEAP-CAPTURE]).
#[tokio::test(flavor = "multi_thread")]
async fn a_small_heap_is_captured_once_in_the_default_buffer() {
    let fixture = grown_fixture().await;
    let mut seen = HEAP_BURST_PAYLOADS;
    let permutations: [&[&str]; 4] = [
        &[],
        &["--max-buffer-mb", "1024"],
        &["--max-buffer-mb", "4096"],
        &["--buffer-mb", "512"],
    ];
    for flags in permutations {
        let whole = capture(fixture.pid, flags);
        let count = assert_complete(&whole, flags);
        assert!(
            count >= seen,
            "{flags:?}: the heap only grows, {count} after {seen}"
        );
        seen = count;
        let expected = if flags.first() == Some(&"--buffer-mb") {
            512
        } else {
            FLOOR_MB
        };
        assert_eq!(whole.buffers, [expected], "{flags:?}: one capture");
        assert_eq!(whole.lost, [0], "{flags:?}: nothing dropped");
    }
}

/// A heap no buffer under the ceiling holds is refused, naming the dropped
/// events and the buffer that filled, and never summarised as a smaller heap:
/// lost edges cut live objects off from their roots ([PROF-DOTNET-HEAP-CAPTURE]).
#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_that_loses_events_fails_instead_of_misreporting_the_heap() {
    let fixture = grown_fixture().await;
    let permutations: [(&[&str], &[u64]); 4] = [
        (&["--buffer-mb", "1", "--max-buffer-mb", "1"], &[1]),
        (&["--buffer-mb", "8", "--max-buffer-mb", "1"], &[1]),
        (&["--max-buffer-mb", "1"], &[1]),
        (&["--buffer-mb", "1", "--max-buffer-mb", "2"], &[1, 2]),
    ];
    for (flags, buffers) in permutations {
        let refused = capture(fixture.pid, flags);
        let last = &refused.last;
        assert_eq!(refused.code, Some(1), "{flags:?}: {last}");
        assert_eq!(last["kind"], "failure", "{flags:?}: {last}");
        assert_eq!(last["error_kind"], "Failed", "{flags:?}: {last}");
        let message = last["message"].as_str().unwrap_or_default();
        let filled = buffers.last().expect("a buffer");
        assert!(
            message.contains("dropped") && message.contains(&format!("{filled} MB capture buffer")),
            "{flags:?}: the failure says why: {message}"
        );
        assert!(
            !refused.graph.exists(),
            "{flags:?}: no partial graph is kept"
        );
        assert_eq!(
            refused.buffers, buffers,
            "{flags:?}: every buffer up to the ceiling"
        );
        assert_eq!(refused.lost.len(), buffers.len(), "{flags:?}");
        assert!(
            refused.lost.iter().all(|lost| *lost > 0),
            "{flags:?}: {:?}",
            refused.lost
        );
    }
}
