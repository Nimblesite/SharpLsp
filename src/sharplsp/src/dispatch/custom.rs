//! Custom `sharplsp/*`, `NuGet`, project-edit and command requests.

use anyhow::Result;
use lsp_server::Request;
use tracing::warn;

use crate::host_state::Host;
use crate::tree_sitter_parse::TsParsers;
use crate::{
    hot_reload, import_command, nuget, project_edit, project_sources, proof_origin, razor,
    sort_members, statement_stop,
};

use super::RequestContext;

/// Route custom and profiler requests.
pub(super) fn handle_custom_request(
    req: Request,
    ctx: RequestContext<'_>,
) -> Result<serde_json::Value> {
    let host = ctx.host;
    let RequestContext {
        parsers,
        connection,
        runtime,
        csharp: csharp_sidecar,
        fsharp: fsharp_sidecar,
        ..
    } = ctx;
    let engines = [csharp_sidecar, fsharp_sidecar];
    match req.method.as_str() {
        "sharplsp/sortMembers" => handle_sort_members(host, req, parsers),
        "sharplsp/statementStop" => handle_statement_stop(host, req, parsers),
        "sharplsp/proofOrigin" => proof_origin::handle_request(host, req, parsers),
        "sharplsp/verify/addVerifiers" => crate::verify_config_edit::handle_request(req),
        "sharplsp/relatedFiles" => crate::related_files::handle(req),
        "sharplsp/adjacentMember" => {
            crate::member_navigation::handle(req, parsers, host, runtime, engines)
        }
        "sharplsp/hotReload" => hot_reload::handle(req, runtime, csharp_sidecar),
        razor::HTML_PROJECTION => razor::handle_html_projection(req, runtime, csharp_sidecar),
        // NuGet package management
        "sharplsp/nuget/targets" => nuget::handlers::handle_targets(req),
        "sharplsp/nuget/search" => nuget::handlers::handle_search(host, req, runtime),
        "sharplsp/nuget/versions" => nuget::handlers::handle_versions(host, req, runtime),
        "sharplsp/nuget/installed" => nuget::handlers::handle_installed(host, req, runtime),
        "sharplsp/nuget/updatePreview" => nuget::update::handle_preview(host, req, runtime),
        "sharplsp/nuget/install" => {
            nuget::handlers::handle_install(host, req, runtime, connection.sender.clone(), engines)
        }
        "sharplsp/nuget/uninstall" => nuget::handlers::handle_uninstall(
            host,
            req,
            runtime,
            connection.sender.clone(),
            engines,
        ),
        "sharplsp/nuget/unused" => {
            nuget::handlers::handle_unused(req, runtime, csharp_sidecar, fsharp_sidecar)
        }
        "sharplsp/nuget/consolidate" => nuget::handlers::handle_consolidate(
            host,
            req,
            runtime,
            connection.sender.clone(),
            engines,
        ),
        // The reference behind an import quick fix ([REFACTOR-IMPORT-REFERENCE])
        "workspace/executeCommand" if import_command::is_import_command(&req) => {
            import_command::handle(&req, runtime, connection.sender.clone(), csharp_sidecar)
        }
        // MSBuild compile-order editing (GitHub #493, [SE-ADD-FILE-REQUEST])
        method if project_edit::edit_for(method).is_some() => {
            project_edit::handle(host, req, runtime, csharp_sidecar)
        }
        "sharplsp/project/compileItems" => {
            project_sources::handle_compile_items(req, runtime, fsharp_sidecar)
        }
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
