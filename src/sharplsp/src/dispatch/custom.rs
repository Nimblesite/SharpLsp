//! Custom `sharplsp/*` requests that need no compiler, network or project edit.

use anyhow::Result;
use lsp_server::Request;
use tracing::warn;

use crate::host_state::Host;
use crate::tree_sitter_parse::TsParsers;
use crate::{proof_origin, sort_members, statement_stop};

use super::RequestContext;

/// Route the custom requests the loop answers itself: pure syntax and files.
pub(super) fn handle_custom_request(
    req: Request,
    ctx: RequestContext<'_>,
) -> Result<serde_json::Value> {
    let (host, parsers) = (ctx.host, ctx.parsers);
    match req.method.as_str() {
        "sharplsp/sortMembers" => handle_sort_members(host, req, parsers),
        "sharplsp/statementStop" => handle_statement_stop(host, req, parsers),
        "sharplsp/proofOrigin" => proof_origin::handle_request(host, req, parsers),
        crate::verify_add::METHOD => crate::verify_add::handle_request(host, req),
        "sharplsp/relatedFiles" => crate::related_files::handle(req),
        _ => {
            warn!("Unhandled request: {}", req.method);
            Err(anyhow::anyhow!("method not found"))
        }
    }
}

// ── Custom Request Handling ───────────────────────────────────────

/// Handle the custom `sharplsp/sortMembers` request.
fn handle_sort_members(
    host: &Host,
    req: Request,
    parsers: &TsParsers,
) -> Result<serde_json::Value> {
    let params: sort_members::SortMembersParams = serde_json::from_value(req.params)?;
    let response = sort_members::handle(&params, parsers, host)?;
    Ok(serde_json::to_value(response)?)
}

/// Handle the custom `sharplsp/statementStop` request.
///
/// Classifies one debugger stop position as code or as pure block punctuation,
/// so the DAP router can elide the brace-only stops [DEBUG-FEATURES-STEPPING]
/// requires a step gesture to walk past.
fn handle_statement_stop(
    host: &Host,
    req: Request,
    parsers: &TsParsers,
) -> Result<serde_json::Value> {
    let params: statement_stop::StatementStopParams = serde_json::from_value(req.params)?;
    let response = statement_stop::handle(&params, parsers, host)?;
    Ok(serde_json::to_value(response)?)
}
