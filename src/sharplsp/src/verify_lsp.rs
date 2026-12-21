//! The engine's language-neutral `CodeLens`, code-action and diagnostic
//! descriptors as LSP JSON, each lens and action re-running verification through
//! the host's `sharplsp.lspVerify.*` commands. Implements [VERIFY-ARCHITECTURE-LSP].

use std::path::Path;

use lsp_server::{Message, Notification};
use lspkit_server::verify::commands::command_for;
use lspkit_server::verify::lsp::{file_code_actions, file_code_lenses};
use lspkit_server::verify::wire::{
    DiagnosticSeverityKind, SourceLocation, SourceRange, TargetLanguage, VerificationFileReport,
    VerifyDiagnostic, methods,
};
use serde_json::{Value, json};

use super::COMMAND_PREFIX;
use crate::paths;

/// An LSP range from the engine's zero-based source range.
fn range(span: &SourceRange) -> Value {
    json!({
        "start": { "line": span.start_line, "character": span.start_col },
        "end": { "line": span.end_line, "character": span.end_col },
    })
}

/// One lens per obligation: its verdict badge, clicking re-verifies the file.
pub fn code_lenses(report: &VerificationFileReport) -> Value {
    file_code_lenses(COMMAND_PREFIX, report)
        .into_iter()
        .map(|lens| {
            json!({
                "range": range(&lens.range),
                "command": {
                    "title": lens.title,
                    "command": lens.command,
                    "arguments": [{ "file_path": lens.file_path }],
                },
            })
        })
        .collect()
}

/// Verify the file, plus one test-generation action per .NET language, F# first,
/// when its verifier supports it; each carries the command's complete params.
pub fn code_actions(report: &VerificationFileReport, generates: bool) -> Value {
    let generate = command_for(COMMAND_PREFIX, methods::GENERATE_TESTS);
    file_code_actions(COMMAND_PREFIX, report, generates)
        .into_iter()
        .flat_map(|action| {
            let file = &action.file_path;
            if action.command != generate {
                let params = json!({ "file_path": file });
                return vec![code_action(&action.title, &action.command, &params)];
            }
            [
                ("F#", TargetLanguage::FSharp),
                ("C#", TargetLanguage::CSharp),
            ]
            .map(|(name, language)| {
                let params = json!({ "file_path": file, "target_language": language });
                code_action(&format!("Generate {name} tests"), &generate, &params)
            })
            .to_vec()
        })
        .collect()
}

/// One `source` code action running `command` with `params`.
fn code_action(title: &str, command: &str, params: &Value) -> Value {
    json!({
        "title": title,
        "kind": "source",
        "command": { "title": title, "command": command, "arguments": [params] },
    })
}

/// The `textDocument/publishDiagnostics` that shows `report`'s diagnostics, each
/// sourced from its verifier; `None` when the path is not a file URI.
pub fn publication(file_path: &str, report: Option<&VerificationFileReport>) -> Option<Message> {
    let uri = paths::native_path_to_uri(Path::new(file_path)).ok()?;
    let diagnostics: Vec<Value> = report.map_or_else(Vec::new, |report| {
        let source = report.verifier_id.as_str();
        report
            .diagnostics
            .iter()
            .map(|d| diagnostic(d, source))
            .collect()
    });
    let params = json!({ "uri": uri, "diagnostics": diagnostics });
    let notice = Notification::new("textDocument/publishDiagnostics".to_owned(), params);
    Some(Message::Notification(notice))
}

/// One LSP diagnostic; related locations (both diverging protocol parties, the
/// linked theorem) become `relatedInformation`.
fn diagnostic(diagnostic: &VerifyDiagnostic, source: &str) -> Value {
    let severity = match diagnostic.severity {
        DiagnosticSeverityKind::Error => 1,
        DiagnosticSeverityKind::Warning => 2,
        DiagnosticSeverityKind::Information => 3,
        DiagnosticSeverityKind::Hint => 4,
    };
    let related: Vec<Value> = diagnostic.related.iter().filter_map(related).collect();
    json!({
        "range": range(&diagnostic.range),
        "severity": severity,
        "code": diagnostic.code,
        "source": source,
        "message": diagnostic.message,
        "relatedInformation": related,
    })
}

/// A related location as LSP `DiagnosticRelatedInformation`.
fn related(location: &SourceLocation) -> Option<Value> {
    let uri = paths::native_path_to_uri(Path::new(&location.file_path)).ok()?;
    Some(json!({
        "location": { "uri": uri, "range": range(&location.range) },
        "message": location.label.clone().unwrap_or_default(),
    }))
}
