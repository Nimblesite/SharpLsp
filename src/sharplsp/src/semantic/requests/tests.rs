//! The request lifetime rules: supersession, retries, debounce and partial results.
use super::*;

#[test]
fn only_superseded_semantic_requests_answer_content_modified() {
    let superseded_error = || HandlerResult::Err(JsonRpcError::new(SUPERSEDED, "superseded"));
    let code = |result: HandlerResult| match result {
        HandlerResult::Err(error) => Some(error.code),
        _ => None,
    };
    for method in METHODS.into_iter().chain(editor::methods()) {
        assert!(handles_background(method));
        assert_eq!(
            code(superseded(method, superseded_error())),
            Some(CONTENT_MODIFIED),
            "{method} drops silently"
        );
        let cancelled = HandlerResult::Err(JsonRpcError::new(-32800, "cancelled"));
        assert_eq!(code(superseded(method, cancelled)), Some(-32800));
    }
    for method in ["textDocument/codeLens", "textDocument/diagnostic"] {
        assert!(!handles(method));
        let kept = superseded(method, superseded_error());
        assert_eq!(code(kept), Some(SUPERSEDED), "{method} still retriggers");
    }
    let answered = superseded("textDocument/hover", HandlerResult::Ok(Value::Null));
    assert!(matches!(answered, HandlerResult::Ok(Value::Null)));
}

#[test]
fn a_request_superseded_by_anything_but_its_own_edit_is_asked_again() {
    let request = |id: i32, method: &str| Request {
        id: id.into(),
        method: method.to_owned(),
        params: Value::Null,
    };
    let host = Host::default();
    let superseded_error = || HandlerResult::Err(JsonRpcError::new(SUPERSEDED, "superseded"));
    let (hover, key) = (request(880_001, "textDocument/hover"), "/retry/program.cs");
    assert!(
        !asks_again(&host, &hover, &superseded_error()),
        "unknown until it arrives"
    );
    arrived(&host, &hover, key);
    assert!(
        asks_again(&host, &hover, &superseded_error()),
        "a reload superseded it"
    );
    let cancelled = HandlerResult::Err(JsonRpcError::new(-32800, "cancelled"));
    assert!(!asks_again(&host, &hover, &cancelled), "a cancel is final");
    assert!(!asks_again(&host, &hover, &HandlerResult::Ok(Value::Null)));
    let lens = request(880_002, "textDocument/codeLens");
    arrived(&host, &lens, key);
    assert!(
        !asks_again(&host, &lens, &superseded_error()),
        "a lens retriggers"
    );

    // Another document's change is not its own; its own ends it.
    document_changed(&host, "/retry/other.cs");
    assert!(asks_again(&host, &hover, &superseded_error()));
    document_changed(&host, key);
    assert!(
        !asks_again(&host, &hover, &superseded_error()),
        "its own edit ends it"
    );
    // A request that arrives after the edit is not ended by it.
    let later = request(880_003, "textDocument/definition");
    arrived(&host, &later, key);
    assert!(asks_again(&host, &later, &superseded_error()));
    finished(&host, &later);
    assert!(
        !asks_again(&host, &later, &superseded_error()),
        "answered requests are forgotten"
    );
    finished(&host, &hover);
    finished(&host, &lens);
}

/// A rename a reload superseded is the user's gesture, not a retrigger:
/// it is asked again, and its own edit still ends it.
#[test]
fn a_rename_superseded_by_a_reload_is_asked_again() {
    let rename = Request {
        id: 880_004.into(),
        method: "textDocument/rename".to_owned(),
        params: Value::Null,
    };
    let host = Host::default();
    let superseded_error = || HandlerResult::Err(JsonRpcError::new(SUPERSEDED, "superseded"));
    let key = "/retry/rename.fs";
    arrived(&host, &rename, key);
    assert!(
        asks_again(&host, &rename, &superseded_error()),
        "a reload superseded it"
    );
    let code = match superseded(&rename.method, superseded_error()) {
        HandlerResult::Err(error) => Some(error.code),
        _ => None,
    };
    assert_eq!(
        code,
        Some(SUPERSEDED),
        "out of budget it stays retryable, never dropped as content modified"
    );
    document_changed(&host, key);
    assert!(
        !asks_again(&host, &rename, &superseded_error()),
        "its own edit ends it"
    );
    finished(&host, &rename);
}

#[test]
fn a_large_answer_streams_in_order_and_small_ones_do_not() {
    use std::cell::RefCell;
    let token = ProgressToken::String("refs".to_owned());
    let sent: RefCell<Vec<(ProgressToken, Value)>> = RefCell::new(Vec::new());
    let partial = |token: &ProgressToken, value: &Value| {
        sent.borrow_mut().push((token.clone(), value.clone()));
        Ok(())
    };
    let answer = |count: u32| Value::Array((0..count).map(Value::from).collect());

    let large = streamed(Some(&token), answer(450), &partial).ok();
    assert_eq!(large, Some(serde_json::json!([])), "the response is empty");
    let sizes: Vec<usize> = sent
        .borrow()
        .iter()
        .map(|(_, chunk)| chunk.as_array().map_or(0, Vec::len))
        .collect();
    assert_eq!(sizes, [200, 200, 50]);
    assert!(
        sent.borrow()
            .iter()
            .all(|(sent_under, _)| *sent_under == token)
    );
    let all: Vec<Value> = sent
        .borrow()
        .iter()
        .flat_map(|(_, chunk)| chunk.as_array().cloned().unwrap_or_default())
        .collect();
    assert_eq!(Value::Array(all), answer(450), "every location, in order");

    sent.borrow_mut().clear();
    assert_eq!(
        streamed(Some(&token), answer(200), &partial).ok(),
        Some(answer(200))
    );
    assert_eq!(
        streamed(None, answer(450), &partial).ok(),
        Some(answer(450))
    );
    assert_eq!(
        streamed(Some(&token), Value::Null, &partial).ok(),
        Some(Value::Null)
    );
    assert!(sent.borrow().is_empty(), "nothing else is streamed");

    let ended = |_: &ProgressToken, _: &Value| anyhow::bail!("request cancelled");
    assert!(streamed(Some(&token), answer(450), &ended).is_err());
}

#[test]
fn only_references_ask_for_partial_results() {
    let request = |method: &str, params: Value| Request {
        id: 1.into(),
        method: method.to_owned(),
        params,
    };
    let with_token = serde_json::json!({"partialResultToken": "refs"});
    assert_eq!(
        partial_token(&request("textDocument/references", with_token.clone())),
        Some(ProgressToken::String("refs".to_owned()))
    );
    let numbered = serde_json::json!({"partialResultToken": 7});
    assert_eq!(
        partial_token(&request("textDocument/references", numbered)),
        Some(ProgressToken::Number(7))
    );
    assert_eq!(
        partial_token(&request("textDocument/definition", with_token)),
        None
    );
    let without = serde_json::json!({"textDocument": {"uri": "file:///a.cs"}});
    assert_eq!(
        partial_token(&request("textDocument/references", without)),
        None
    );
}

#[test]
fn the_debounce_window_runs_from_the_last_edit() {
    let host = Host::default();
    let configure = |window| host.requests.debounce_ms.set(window);
    assert_eq!(configure(0), 150, "the default window");
    edited(&host);
    assert_eq!(
        remaining(&host),
        Duration::ZERO,
        "a zero window never waits"
    );
    assert_eq!(configure(60_000), 0);
    edited(&host);
    let left = remaining(&host);
    assert!(left > Duration::from_secs(59) && left <= Duration::from_secs(60));
    assert_eq!(configure(150), 60_000);
    std::thread::sleep(Duration::from_millis(160));
    assert_eq!(remaining(&host), Duration::ZERO, "the window has passed");
}
