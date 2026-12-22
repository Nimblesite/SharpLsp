//! Tests for the shared `workspace/executeCommand` plumbing
//! ([PROFILER-SHARED-LIBRARY-HOST], [VERIFY-ARCHITECTURE-LSP]).

use super::*;

/// A current-thread runtime for driving one response.
fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

/// The one response `receiver` holds, and proof that nothing follows it.
fn only_response(receiver: &crossbeam_channel::Receiver<Message>) -> anyhow::Result<Response> {
    let Ok(Message::Response(response)) = receiver.try_recv() else {
        anyhow::bail!("one response expected");
    };
    anyhow::ensure!(receiver.try_recv().is_err(), "exactly one response");
    Ok(response)
}

#[test]
fn anything_but_one_params_object_is_refused() -> anyhow::Result<()> {
    let refused = [
        serde_json::json!([]),
        serde_json::json!([{}, {}]),
        serde_json::json!([42]),
        serde_json::json!(["pid=1"]),
        serde_json::json!([null]),
        serde_json::json!("pid=1"),
    ];
    for arguments in refused {
        let params = serde_json::json!({ "command": "sharplsp.lspVerify.verifyFile", "arguments": arguments });
        let Some((name, args)) = command_call(&params) else {
            anyhow::bail!("{params} names a command");
        };
        anyhow::ensure!(name == "sharplsp.lspVerify.verifyFile");
        anyhow::ensure!(args.is_err(), "{arguments} is not one params object");
    }
    Ok(())
}

#[test]
fn one_params_object_or_no_argument_list_is_accepted() -> anyhow::Result<()> {
    let accepted = [
        (serde_json::json!({ "command": "c" }), serde_json::json!({})),
        (
            serde_json::json!({ "command": "c", "arguments": null }),
            serde_json::json!({}),
        ),
        (
            serde_json::json!({ "command": "c", "arguments": [{}] }),
            serde_json::json!({}),
        ),
        (
            serde_json::json!({ "command": "c", "arguments": [{ "pid": 7 }] }),
            serde_json::json!({ "pid": 7 }),
        ),
    ];
    for (params, expected) in accepted {
        let call = command_call(&params);
        anyhow::ensure!(call.map(|(_, args)| args) == Some(Ok(expected)), "{params}");
    }
    anyhow::ensure!(command_call(&serde_json::json!({ "arguments": [] })).is_none());
    Ok(())
}

#[test]
fn a_cancelled_request_answers_once_with_the_cancelled_code() -> anyhow::Result<()> {
    let (sender, receiver) = crossbeam_channel::unbounded();
    let mut in_flight = InFlight::default();
    let id = RequestId::from(9);
    let cancelled = in_flight.track(&id);
    in_flight.cancel(&serde_json::json!({ "id": 9 }));
    in_flight.cancel(&serde_json::json!({ "id": 9 }));
    in_flight.cancel(&serde_json::json!({ "id": "unknown" }));
    let never = std::future::pending::<Result<Value, CommandError>>();
    runtime()?.block_on(respond(id, "test", never, cancelled, sender));
    let response = only_response(&receiver)?;
    anyhow::ensure!(response.response_result.err().map(|e| e.code) == Some(REQUEST_CANCELLED));
    Ok(())
}

#[test]
fn finished_work_answers_with_its_value_or_error() -> anyhow::Result<()> {
    let runtime = runtime()?;
    let (sender, receiver) = crossbeam_channel::unbounded();
    let mut in_flight = InFlight::default();
    let outcomes = [
        Ok(serde_json::json!({ "ok": true })),
        Err((-32012, "missing".to_owned())),
    ];
    for (n, outcome) in (0..).zip(outcomes) {
        let id = RequestId::from(n);
        let cancelled = in_flight.track(&id);
        let expected = outcome.clone();
        runtime.block_on(respond(
            id,
            "test",
            async { outcome },
            cancelled,
            sender.clone(),
        ));
        let response = only_response(&receiver)?;
        match expected {
            Ok(value) => anyhow::ensure!(response.response_result.ok() == Some(value)),
            Err((code, message)) => {
                let error = response
                    .response_result
                    .err()
                    .ok_or_else(|| anyhow::anyhow!("an error"))?;
                anyhow::ensure!((error.code, error.message) == (code, message));
            }
        }
    }
    Ok(())
}
