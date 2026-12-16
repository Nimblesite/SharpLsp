//! Server→client requests whose answers the host awaits (`window/showMessageRequest`,
//! `workspace/applyEdit`, `window/workDoneProgress/create`), correlated by
//! lspkit's [`Outbound`](lspkit_server::Outbound): one handle per connection, and an abandoned wait
//! unregisters itself. [LSP-host.outbound] [FIXALL-LSP]

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::Sender;
use lsp_server::{Message, Request, Response};
use serde_json::{Value, json};

use crate::host_state::Host;

/// Send `method` to the editor and wait for its answer; the editor's JSON-RPC
/// error is this call's error.
pub async fn ask(
    host: &Host,
    sender: &Sender<Message>,
    method: &str,
    params: Value,
) -> Result<Value> {
    let (frame, answer) = host.outbound.request(method, params)?;
    let request: Request = serde_json::from_value(serde_json::to_value(frame)?)?;
    sender.send(Message::Request(request))?;
    answer
        .await
        .context("the connection closed before the editor answered")?
        .map_err(|error| anyhow!("the editor refused {method}: {error}"))
}

/// Wake the request `response` answers; `false` when it answers none of ours
/// (a refresh, whose answer nobody awaits).
pub fn deliver(host: &Host, response: &Response) -> bool {
    serde_json::to_value(response)
        .ok()
        .and_then(|mut frame| {
            drop(
                frame
                    .as_object_mut()?
                    .insert("jsonrpc".to_string(), json!("2.0")),
            );
            Some(frame)
        })
        .and_then(|frame| serde_json::from_value(frame).ok())
        .is_some_and(|message| host.outbound.resolve(message).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer reaches exactly the request it names, once; a foreign or
    /// repeated answer wakes nothing; an error answer is the ask's error.
    #[test]
    fn answers_reach_the_request_they_name_once() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (sender, receiver) = crossbeam_channel::unbounded();
        let host = Host::default();
        let asked = |method: &'static str| {
            let (host, sender) = (host.clone(), sender.clone());
            async move { ask(&host, &sender, method, json!({"m": method})).await }
        };
        let (first, second) = runtime.block_on(async {
            let first = tokio::spawn(asked("window/showMessageRequest"));
            let second = tokio::spawn(asked("workspace/applyEdit"));
            tokio::task::yield_now().await;
            let ids: Vec<(String, lsp_server::RequestId)> = receiver
                .try_iter()
                .filter_map(|m| match m {
                    Message::Request(r) => Some((r.method, r.id)),
                    _ => None,
                })
                .collect();
            assert_eq!(ids.len(), 2, "both requests reach the editor: {ids:?}");
            let id_of = |method: &str| ids.iter().find(|(m, _)| m == method).unwrap().1.clone();
            let foreign = Response::new_ok(
                lsp_server::RequestId::from("sharplsp/refresh/1".to_string()),
                Value::Null,
            );
            assert!(!deliver(&host, &foreign), "a refresh answer wakes nothing");
            let applied = Response::new_ok(id_of("workspace/applyEdit"), json!({"applied": true}));
            assert!(deliver(&host, &applied));
            assert!(
                !deliver(&host, &applied),
                "an answered request is answered once"
            );
            let refused = Response::new_err(
                id_of("window/showMessageRequest"),
                -32_603,
                "no".to_string(),
            );
            assert!(deliver(&host, &refused));
            (first.await.unwrap(), second.await.unwrap())
        });
        assert!(
            first
                .unwrap_err()
                .to_string()
                .contains("window/showMessageRequest")
        );
        assert_eq!(second.unwrap(), json!({"applied": true}));
    }
}
