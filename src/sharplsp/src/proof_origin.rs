//! Custom `sharplsp/proofOrigin` request: the Muro equation a generated test checks.
//!
//! Muro `v0.28.23` turns each closed equation of a book into one xUnit fact,
//! F# with `--backend fsharp-test` and C# with `--backend csharp-test`, whose
//! `DisplayName` is `"<file>.muro:<line> <def>"`
//! ([manual/fsharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/fsharp-test.md),
//! [manual/csharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/csharp-test.md)).
//! Go to Proof Definition reads that attribute argument from the concrete syntax
//! tree of the test's declaration, never from the text of the line, and finds
//! `<file>` from the test file's folder upward: Muro writes it relative to the
//! project root (`mix muro.gen`) or the emitting directory (`mix muro.emit`).
//!
//! A passing generated test is evidence about one call, not a proof; this only
//! navigates and never feeds a verdict ([VERIFY-INVARIANTS-SOUNDNESS]).
//!
//! Implements [VERIFY-UI-TEST-EXPLORER].

use anyhow::Result;
use lsp_server::Request;
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Tree};

use crate::host_state::Host;
use crate::paths::{directory_of, find_upward, native_path_to_uri, uri_to_path};
use crate::tree_sitter_parse::{TsParsers, parse_file};

/// C# methods and F# `let` bindings: the declarations a test attribute decorates.
const DECLARATIONS: [&str; 2] = ["method_declaration", "declaration_expression"];

/// C# `[...]` lists and F# `[<...>]` sets: where a declaration's attributes live.
const ATTRIBUTE_CONTAINERS: [&str; 2] = ["attribute_list", "attributes"];

/// The named attribute argument Muro writes its label into.
const DISPLAY_NAME: &str = "DisplayName";

/// Request params for `sharplsp/proofOrigin`: a test's declaration.
#[derive(Debug, Deserialize)]
pub struct ProofOriginParams {
    /// URI of the generated F# or C# test file.
    pub uri: String,
    /// Zero-based line inside the test's declaration (its name or an attribute).
    pub line: u32,
}

/// The Muro equation a generated test checks.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofOrigin {
    /// URI of the `.muro` book.
    pub uri: String,
    /// Zero-based line of the equation.
    pub line: u32,
    /// The Muro definition's name, hyphens and all.
    pub definition: String,
}

/// A parsed `"<file>.muro:<line> <def>"` label.
#[derive(Debug, PartialEq, Eq)]
struct MuroLabel<'a> {
    /// The book, relative to the directory Muro ran in.
    file: &'a str,
    /// One-based line of the equation.
    line: u32,
    /// The definition's name.
    definition: &'a str,
}

/// Route `sharplsp/proofOrigin`; `null` when the declaration has no Muro label.
pub fn handle_request(host: &Host, req: Request, parsers: &TsParsers) -> Result<serde_json::Value> {
    let params: ProofOriginParams = serde_json::from_value(req.params)?;
    Ok(serde_json::to_value(handle(&params, parsers, host)?)?)
}

/// The Muro equation behind the test declared at `params`, if any.
pub fn handle(
    params: &ProofOriginParams,
    parsers: &TsParsers,
    host: &Host,
) -> Result<Option<ProofOrigin>> {
    let file_path = uri_to_path(&params.uri)?;
    let (source, tree) = parse_file(&file_path, parsers, host)?;
    let Some(label) = display_name_at(&tree, &source, params.line) else {
        return Ok(None);
    };
    let Some(muro) = parse_label(&label) else {
        return Ok(None);
    };
    let Some(book) = directory_of(&file_path).and_then(|dir| find_upward(&dir, muro.file)) else {
        tracing::debug!(test = %params.uri, "proof origin label names a book that does not exist");
        return Ok(None);
    };
    Ok(Some(ProofOrigin {
        uri: native_path_to_uri(&book)?,
        line: muro.line.saturating_sub(1),
        definition: muro.definition.to_owned(),
    }))
}

/// The `DisplayName` string on the attributes of the declaration covering `line`.
fn display_name_at(tree: &Tree, source: &str, line: u32) -> Option<String> {
    let row = usize::try_from(line).ok()?;
    let declaration = innermost_declaration(tree.root_node(), row)?;
    let mut cursor = declaration.walk();
    declaration
        .named_children(&mut cursor)
        .filter(|child| ATTRIBUTE_CONTAINERS.contains(&child.kind()))
        .find_map(|attributes| display_name_in(attributes, source))
}

/// The smallest test-shaped declaration whose rows include `row`.
fn innermost_declaration(node: Node<'_>, row: usize) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    let inner = node
        .named_children(&mut cursor)
        .filter(|child| child.start_position().row <= row && row <= child.end_position().row)
        .find_map(|child| innermost_declaration(child, row));
    inner.or_else(|| DECLARATIONS.contains(&node.kind()).then_some(node))
}

/// `DisplayName = "..."` anywhere inside one attribute container.
fn display_name_in(node: Node<'_>, source: &str) -> Option<String> {
    named_argument(node, source).or_else(|| {
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .find_map(|child| display_name_in(child, source))
    })
}

/// The string a `DisplayName` argument node assigns: C# `attribute_argument`
/// (`name:` field, then a `string_literal`) or F# `infix_expression`
/// (`DisplayName`, `=`, then a string `const`).
fn named_argument(node: Node<'_>, source: &str) -> Option<String> {
    let text = |n: Node<'_>| n.utf8_text(source.as_bytes()).ok();
    let (name, value) = match node.kind() {
        "attribute_argument" => (
            node.child_by_field_name("name")?,
            node.named_child(1)
                .filter(|value| value.kind() == "string_literal")?,
        ),
        "infix_expression" => {
            let operator = node.named_child(1).filter(|op| text(*op) == Some("="))?;
            (
                node.named_child(0)?,
                operator
                    .next_named_sibling()
                    .filter(|v| v.kind() == "const")?,
            )
        }
        _ => return None,
    };
    (text(name)? == DISPLAY_NAME).then_some(())?;
    let quoted = text(value)?;
    Some(quoted.strip_prefix('"')?.strip_suffix('"')?.to_owned())
}

/// Split `"<file>.muro:<line> <def>"`; anything else is not a Muro label.
fn parse_label(label: &str) -> Option<MuroLabel<'_>> {
    const BOOK: &str = ".muro:";
    let split = label.find(BOOK)?;
    let file = label.get(..split + BOOK.len() - 1)?;
    let (line, definition) = label.get(split + BOOK.len()..)?.split_once(' ')?;
    let line = line.parse::<u32>().ok().filter(|line| *line > 0)?;
    let named = file.len() > BOOK.len() - 1;
    (named && !definition.is_empty() && !definition.contains(char::is_whitespace)).then_some(
        MuroLabel {
            file,
            line,
            definition,
        },
    )
}

#[cfg(test)]
#[path = "proof_origin_tests.rs"]
mod tests;
