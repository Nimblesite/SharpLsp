//! Custom `sharplsp/*`, `NuGet`, project-edit and command requests.

use std::sync::Arc;

use anyhow::Result;
use lsp_server::Request;
use tracing::warn;

use crate::sidecar::manager::SidecarManager;
use crate::tree_sitter_parse::TsParsers;
use crate::vfs::Vfs;
use crate::{
    hot_reload, import_command, nuget, project_edit, project_sources, razor, sort_members,
    statement_stop, workspace_symbols,
};

use super::RequestContext;

/// Route custom and profiler requests.
pub(super) fn handle_custom_request(
    req: Request,
    ctx: RequestContext<'_>,
) -> Result<serde_json::Value> {
    let RequestContext {
        parsers,
        vfs,
        connection,
        runtime,
        csharp: csharp_sidecar,
        fsharp: fsharp_sidecar,
        ..
    } = ctx;
    let engines = [csharp_sidecar, fsharp_sidecar];
    match req.method.as_str() {
        "sharplsp/workspaceSymbols" => handle_workspace_symbols(
            req,
            parsers,
            vfs,
            runtime,
            csharp_sidecar.or(fsharp_sidecar),
            fsharp_sidecar,
        ),
        "sharplsp/sortMembers" => handle_sort_members(req, parsers, vfs),
        "sharplsp/statementStop" => handle_statement_stop(req, parsers, vfs),
        "sharplsp/relatedFiles" => crate::related_files::handle(req),
        "sharplsp/adjacentMember" => {
            crate::member_navigation::handle(req, parsers, vfs, runtime, engines)
        }
        "sharplsp/hotReload" => hot_reload::handle(req, runtime, csharp_sidecar),
        razor::HTML_PROJECTION => razor::handle_html_projection(req, runtime, csharp_sidecar),
        // NuGet package management
        "sharplsp/nuget/targets" => nuget::handlers::handle_targets(req),
        "sharplsp/nuget/search" => nuget::handlers::handle_search(req, runtime),
        "sharplsp/nuget/versions" => nuget::handlers::handle_versions(req, runtime),
        "sharplsp/nuget/installed" => nuget::handlers::handle_installed(req, runtime),
        "sharplsp/nuget/updatePreview" => nuget::update::handle_preview(req, runtime),
        "sharplsp/nuget/install" => {
            nuget::handlers::handle_install(req, runtime, connection.sender.clone(), engines)
        }
        "sharplsp/nuget/uninstall" => {
            nuget::handlers::handle_uninstall(req, runtime, connection.sender.clone(), engines)
        }
        "sharplsp/nuget/unused" => {
            nuget::handlers::handle_unused(req, runtime, csharp_sidecar, fsharp_sidecar)
        }
        "sharplsp/nuget/consolidate" => {
            nuget::handlers::handle_consolidate(req, runtime, connection.sender.clone(), engines)
        }
        // The reference behind an import quick fix ([REFACTOR-IMPORT-REFERENCE])
        "workspace/executeCommand" if import_command::is_import_command(&req) => {
            import_command::handle(&req, runtime, connection.sender.clone(), csharp_sidecar)
        }
        // The vulnerable-package update quick fix ([PKG-VULN-FIX])
        "workspace/executeCommand" if nuget::vulnerability::command::is_update_command(&req) => {
            nuget::vulnerability::command::handle(&req, runtime, connection.sender.clone(), engines)
        }
        // Vulnerable-package fix-all and fix-and-enforce ([PKG-VULN-FIX], [FIXALL-ENFORCE])
        "workspace/executeCommand" if nuget::vulnerability::fix_all::is_fix_all_command(&req) => {
            nuget::vulnerability::fix_all::handle(&req, vfs, runtime, &connection.sender, engines)
        }
        // MSBuild compile-order editing (GitHub #493, [SE-ADD-FILE-REQUEST])
        method if project_edit::edit_for(method).is_some() => {
            project_edit::handle(req, runtime, csharp_sidecar)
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

/// Handle the custom `sharplsp/workspaceSymbols` request.
fn handle_workspace_symbols(
    req: Request,
    parsers: &TsParsers,
    vfs: &Vfs,
    runtime: &tokio::runtime::Runtime,
    solution_sidecar: Option<&Arc<SidecarManager>>,
    fsharp_sidecar: Option<&Arc<SidecarManager>>,
) -> Result<serde_json::Value> {
    let params: workspace_symbols::WorkspaceSymbolsParams = serde_json::from_value(req.params)?;
    let response = workspace_symbols::handle(
        &params,
        parsers,
        vfs,
        runtime,
        solution_sidecar,
        fsharp_sidecar,
    )?;
    Ok(serde_json::to_value(response)?)
}

/// Handle the custom `sharplsp/sortMembers` request.
fn handle_sort_members(req: Request, parsers: &TsParsers, vfs: &Vfs) -> Result<serde_json::Value> {
    let params: sort_members::SortMembersParams = serde_json::from_value(req.params)?;
    let response = sort_members::handle(&params, parsers, vfs)?;
    Ok(serde_json::to_value(response)?)
}

/// Handle the custom `sharplsp/statementStop` request.
///
/// Classifies one debugger stop position as code or as pure block punctuation,
/// so the DAP router can elide the brace-only stops [DEBUG-FEATURES-STEPPING]
/// requires a step gesture to walk past.
fn handle_statement_stop(
    req: Request,
    parsers: &TsParsers,
    vfs: &Vfs,
) -> Result<serde_json::Value> {
    let params: statement_stop::StatementStopParams = serde_json::from_value(req.params)?;
    let response = statement_stop::handle(&params, parsers, vfs)?;
    Ok(serde_json::to_value(response)?)
}
