//! The engine's language-neutral `CodeLens` and code-action descriptors as LSP
//! JSON, each lens and action re-running verification through the host's
//! `sharplsp.lspVerify.*` commands. Implements [VERIFY-ARCHITECTURE-LSP].

use lspkit_server::verify::lsp::{file_code_actions, file_code_lenses};
use lspkit_server::verify::wire::{SourceRange, VerificationFileReport};
use serde_json::{Value, json};

use super::COMMAND_PREFIX;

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

/// Verify the file, plus test generation when its verifier supports it.
pub fn code_actions(report: &VerificationFileReport, generates: bool) -> Value {
    file_code_actions(COMMAND_PREFIX, report, generates)
        .into_iter()
        .map(|action| {
            json!({
                "title": action.title,
                "kind": "source",
                "command": {
                    "title": action.title,
                    "command": action.command,
                    "arguments": [{ "file_path": action.file_path }],
                },
            })
        })
        .collect()
}
