//! The engine's language-neutral `CodeLens`, code-action and diagnostic
//! descriptors as LSP JSON, each lens and action re-running verification through
//! the host's `sharplsp.lspVerify.*` commands. Implements [VERIFY-ARCHITECTURE-LSP].

use lsp_server::{Message, Notification};
use lspkit_server::verify::commands::command_for;
use lspkit_server::verify::lsp::{file_code_actions, file_code_lenses, obligation_badge};
use lspkit_server::verify::wire::{
    CodeBridgeLink, DiagnosticSeverityKind, SourceLocation, SourceRange, TargetLanguage,
    VerificationFileReport, VerificationObligation, VerificationWorkspaceReport, VerifyDiagnostic,
    methods,
};
use serde_json::{Value, json};

use super::COMMAND_PREFIX;

/// The editor command that opens a linked proof at its statement.
const OPEN_PROOF: &str = "sharplsp.verify.openProof";

/// An LSP range from the engine's zero-based source range.
fn range(span: &SourceRange) -> Value {
    json!({
        "start": { "line": span.start_line, "character": span.start_col },
        "end": { "line": span.end_line, "character": span.end_col },
    })
}

/// One lens per guarantee the workspace lists in `shown`, so a proof says what the Proof
/// Explorer does: its verdict badge, clicking re-verifies the reported file.
pub fn code_lenses(workspace: Option<&VerificationWorkspaceReport>, shown: &str) -> Value {
    let files = workspace.into_iter().flat_map(|report| &report.files);
    files
        .flat_map(|file| file_code_lenses(COMMAND_PREFIX, file, shown))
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
/// sourced from its verifier; `None` when `uri_of` cannot address the file.
pub fn publication(
    report: &VerificationFileReport,
    uri_of: &dyn Fn(&str) -> Option<String>,
) -> Option<Message> {
    let uri = uri_of(&report.file_path)?;
    let diagnostics = report
        .diagnostics
        .iter()
        .map(|found| diagnostic(found, &report.verifier_id, uri_of))
        .collect();
    Some(publish(&json!(uri), &diagnostics))
}

/// A command's `answer`, the systems in it in the order of their names, never of their
/// registration: no system comes first for being built in ([VERIFY-GENERIC-NEUTRAL]).
pub fn by_name(mut answer: Value) -> Value {
    let systems = answer.get_mut("verifiers").and_then(Value::as_array_mut);
    if let Some(systems) = systems {
        systems.sort_by_key(|system| system["display_name"].as_str().map(str::to_lowercase));
    }
    answer
}

/// The publication that clears the diagnostics of `uri`.
pub fn clearance(uri: &str) -> Message {
    publish(&json!(uri), &json!([]))
}

/// The obligations that speak about a C# or F# method, with their links.
pub fn linked(
    report: Option<&VerificationWorkspaceReport>,
) -> Vec<(&VerificationObligation, &CodeBridgeLink)> {
    let files = report.into_iter().flat_map(|report| &report.files);
    files
        .flat_map(|file| &file.obligations)
        .filter_map(|row| Some((row, row.bridge.as_ref()?)))
        .collect()
}

/// What one guarantee's lenses show, and where.
#[derive(PartialEq)]
pub struct Shown<'a> {
    /// Its proof file.
    file: &'a str,
    /// Its line there.
    line: i64,
    /// Its verdict in words.
    badge: String,
    /// What it promises.
    promise: &'a str,
    /// The method it speaks about.
    link: Option<&'a CodeBridgeLink>,
}

/// Everything the lenses on proofs and on C# and F# methods show, how long a check took aside.
pub fn shown_on_lenses(report: Option<&VerificationWorkspaceReport>) -> Vec<Shown<'_>> {
    let files = report.into_iter().flat_map(|report| &report.files);
    let rows = files.flat_map(|file| &file.obligations);
    rows.map(|row| Shown {
        file: &row.file_path,
        line: row.range.start_line,
        badge: obligation_badge(row),
        promise: row.detail.as_ref().unwrap_or(&row.name),
        link: row.bridge.as_ref(),
    })
    .collect()
}

/// Whether `file` has other problems than it had in `previous`.
pub fn problems_changed(
    previous: Option<&VerificationWorkspaceReport>,
    file: &VerificationFileReport,
) -> bool {
    let files = previous.into_iter().flat_map(|report| &report.files);
    let before = files
        .filter(|known| known.file_path == file.file_path)
        .flat_map(|known| &known.diagnostics);
    !before.eq(&file.diagnostics)
}

/// One lens per guarantee on a method of the C# or F# file `path`: its verdict and what it
/// promises, opening the proof when clicked.
pub fn method_lenses(
    report: Option<&VerificationWorkspaceReport>,
    path: &str,
) -> Vec<lsp_types::CodeLens> {
    linked(report)
        .into_iter()
        .filter(|(_, link)| crate::paths::native_paths_equal(&link.source_file, path))
        .map(|(row, link)| {
            let promise = row.detail.as_ref().unwrap_or(&row.name);
            let line = u32::try_from(link.source_range.start_line).unwrap_or_default();
            let start = lsp_types::Position::new(line, 0);
            lsp_types::CodeLens {
                range: lsp_types::Range::new(start, start),
                command: Some(lsp_types::Command {
                    title: format!("{}: {promise}", obligation_badge(row)),
                    command: OPEN_PROOF.to_owned(),
                    arguments: Some(vec![
                        json!({ "file_path": link.proof_file, "line": link.proof_range.start_line }),
                    ]),
                }),
                data: None,
            }
        })
        .collect()
}

/// Publish `diagnostics`, replacing whatever `uri` showed before.
fn publish(uri: &Value, diagnostics: &Value) -> Message {
    Message::Notification(Notification::new(
        "textDocument/publishDiagnostics".to_owned(),
        json!({ "uri": uri, "diagnostics": diagnostics }),
    ))
}

/// One LSP diagnostic; related locations (both diverging protocol parties, the
/// linked theorem) become `relatedInformation`.
fn diagnostic(
    diagnostic: &VerifyDiagnostic,
    source: &str,
    uri_of: &dyn Fn(&str) -> Option<String>,
) -> Value {
    let severity = match diagnostic.severity {
        DiagnosticSeverityKind::Error => 1,
        DiagnosticSeverityKind::Warning => 2,
        DiagnosticSeverityKind::Information => 3,
        DiagnosticSeverityKind::Hint => 4,
    };
    let related: Vec<Value> = diagnostic
        .related
        .iter()
        .filter_map(|location| related(location, uri_of))
        .collect();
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
fn related(location: &SourceLocation, uri_of: &dyn Fn(&str) -> Option<String>) -> Option<Value> {
    Some(json!({
        "location": { "uri": uri_of(&location.file_path)?, "range": range(&location.range) },
        "message": location.label.clone().unwrap_or_default(),
    }))
}
