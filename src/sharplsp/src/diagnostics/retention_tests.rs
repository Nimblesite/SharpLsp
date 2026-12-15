//! What the push gate keeps after a document closes. [DIAG-PUSH-GATE]

use super::*;

/// Documents a long session opens, edits and closes.
const DOCUMENTS: usize = 300;

/// A placeholder set: the tier-1 restore has not finished yet.
fn placeholder() -> Vec<Diagnostic> {
    vec![Diagnostic {
        code: Some(NumberOrString::String(RESTORE_PENDING_CODE.to_string())),
        message: "restoring".to_string(),
        ..Diagnostic::default()
    }]
}

/// Whether either part of the push gate still holds `uri`.
fn retained(host: &Host, uri: &Uri) -> (bool, bool) {
    let key = uri.as_str();
    host.gate.read(|gate| {
        (
            gate.newest.contains_key(key),
            gate.provisional.contains(key),
        )
    })
}

/// Memory leak: every document ever pushed kept a generation counter and a
/// provisional flag for the host's life, so each file opened, renamed or
/// left behind by a solution switch stayed resident after it closed.
#[test]
fn closed_documents_leave_nothing_in_the_push_gate() {
    let host = &Host::default();
    let (sender, receiver) = crossbeam_channel::unbounded();
    let uris: Vec<Uri> = (0..DOCUMENTS)
        .map(|n| {
            format!("file:///tmp/slsp-retention/Doc{n}.cs")
                .parse()
                .unwrap()
        })
        .collect();

    for uri in &uris {
        let generation = next_generation(host, uri);
        assert!(publish_if_current(host, &sender, uri, generation, placeholder()).unwrap());
        assert!(
            published_set_is_provisional(host, uri),
            "an open placeholder set is provisional"
        );
        clear(host, &sender, uri.clone()).unwrap();
        assert!(
            !published_set_is_provisional(host, uri),
            "a cleared document has nothing provisional"
        );
        assert!(
            !is_current(host, uri, generation),
            "a fetch begun before the close must never publish"
        );
    }

    let kept: Vec<&Uri> = uris
        .iter()
        .filter(|uri| retained(host, uri) != (false, false))
        .collect();
    assert!(
        kept.is_empty(),
        "{} of {DOCUMENTS} closed documents are still held, first {:?}",
        kept.len(),
        kept.first().map(|uri| (uri.as_str(), retained(host, uri)))
    );
    assert_eq!(
        receiver.len(),
        DOCUMENTS * 2,
        "each push and clear published"
    );
}

/// Forgetting a closed document must not let a fetch begun before the close
/// match the reopened document's first generation and publish stale results.
#[test]
fn a_reopened_document_never_reuses_a_closed_generation() {
    let host = &Host::default();
    let (sender, _receiver) = crossbeam_channel::unbounded();
    let uri: Uri = "file:///tmp/slsp-retention/Reopened.cs".parse().unwrap();

    let before_close = next_generation(host, &uri);
    clear(host, &sender, uri.clone()).unwrap();
    let reopened = next_generation(host, &uri);

    assert_ne!(reopened, before_close, "generations are never reused");
    assert!(
        is_current(host, &uri, reopened),
        "the reopened push is current"
    );
    assert!(
        !publish_if_current(host, &sender, &uri, before_close, placeholder()).unwrap(),
        "the pre-close fetch is superseded"
    );
    assert!(
        !published_set_is_provisional(host, &uri),
        "nothing stale published"
    );
}

/// On the push path, a superseding edit immediately cancels the in-flight
/// `workspace/diagnostics` request for the previous generation so bursts of
/// edits never queue stale FCS checks behind each other (#681).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn superseding_push_generation_cancels_in_flight_diagnostics_check() {
    use crate::sidecar::protocol::Envelope;
    use crate::sidecar::transport::FramedTransport;
    use std::time::Duration;

    let host = &Host::default();
    let (stream, peer) = tokio::io::duplex(64 * 1024);
    let manager = Arc::new(SidecarManager::connected_to_stream_for_tests(host, stream).await);
    let mut compiler = FramedTransport::from_stream(peer);
    let mut notices = compiler.take_notifications().unwrap();
    let (sender, receiver) = crossbeam_channel::unbounded();
    let uri: Uri = "file:///tmp/slsp-burst/F39.fs".parse().unwrap();

    // Edit 1 starts a background push check; wait until the compiler sees it.
    request_in_background(
        &tokio::runtime::Handle::current(),
        Arc::clone(&manager),
        sender.clone(),
        uri.clone(),
        "/tmp/slsp-burst/F39.fs".to_string(),
    );
    let first = tokio::time::timeout(Duration::from_secs(5), compiler.read_envelope())
        .await
        .expect("compiler receives edit 1 check")
        .unwrap()
        .unwrap();
    assert_eq!(first.method.as_deref(), Some("workspace/diagnostics"));

    // Edit 2 supersedes edit 1 while edit 1 is still checking: the compiler
    // MUST receive a cancellation frame for edit 1's request id.
    request_in_background(
        &tokio::runtime::Handle::current(),
        Arc::clone(&manager),
        sender.clone(),
        uri.clone(),
        "/tmp/slsp-burst/F39.fs".to_string(),
    );
    let cancel = tokio::time::timeout(Duration::from_secs(2), notices.recv())
        .await
        .expect("#681: superseding edit must cancel the in-flight push diagnostic")
        .unwrap();
    assert_eq!(
        cancel.method.as_deref(),
        Some("$/cancelRequest"),
        "expected cancellation frame, got {cancel:?}"
    );
    let cancelled_id: u32 = rmp_serde::from_slice(&cancel.payload).unwrap();
    assert_eq!(Some(cancelled_id), first.id, "cancels edit 1's check");

    // Compiler finishes edit 1 as cancelled, then serves edit 2 cleanly.
    let err_reply = Envelope {
        id: first.id,
        method: None,
        payload: Vec::new(),
        error: Some("cancelled".to_string()),
    };
    compiler.write_envelope(&err_reply).await.unwrap();

    let second = tokio::time::timeout(Duration::from_secs(5), compiler.read_envelope())
        .await
        .expect("compiler receives edit 2 check")
        .unwrap()
        .unwrap();
    assert_eq!(second.method.as_deref(), Some("workspace/diagnostics"));
    let empty: Vec<()> = Vec::new();
    let ok_reply = Envelope {
        id: second.id,
        method: None,
        payload: rmp_serde::to_vec(&empty).unwrap(),
        error: None,
    };
    compiler.write_envelope(&ok_reply).await.unwrap();

    let published = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("edit 2 publishes diagnostics");
    match published {
        Message::Notification(n) => assert_eq!(n.method, "textDocument/publishDiagnostics"),
        other => panic!("expected publishDiagnostics, got {other:?}"),
    }
    clear(host, &sender, uri).unwrap();
}
