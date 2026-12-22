//! Custom `sharplsp/proofOrigin` request: the statement a generated or conformance test
//! checks, whichever proof system wrote it.
//!
//! This module reads the test's declaration, attributes and all, from the concrete syntax
//! tree. What an attribute means is each system's own business, beside its adapter in
//! [`crate::verifiers`] ([VERIFY-GENERIC-OPEN]). A passing generated or conformance test
//! never counts as a formal proof ([VERIFY-INVARIANTS-SOUNDNESS]).
//!
//! Implements [VERIFY-UI-TEST-EXPLORER].

use std::path::PathBuf;

use anyhow::Result;
use lsp_server::Request;
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Tree};

use crate::host_state::Host;
use crate::paths::{directory_of, uri_to_path};
use crate::tree_sitter_parse::{TsParsers, parse_file};
use crate::verifiers::TEST_ORIGINS;

/// C# methods and F# `let` bindings: the declarations a test attribute decorates.
const DECLARATIONS: [&str; 2] = ["method_declaration", "declaration_expression"];

/// C# `[...]` lists and F# `[<...>]` sets: where a declaration's attributes live.
const ATTRIBUTE_CONTAINERS: [&str; 2] = ["attribute_list", "attributes"];

/// The named attribute argument that holds a test's label.
const DISPLAY_NAME: &str = "DisplayName";

/// Request params for `sharplsp/proofOrigin`: a test's declaration.
#[derive(Debug, Deserialize)]
pub struct ProofOriginParams {
    /// URI of the F# or C# test file.
    pub uri: String,
    /// Zero-based line inside the test's declaration (its name or an attribute).
    pub line: u32,
}

/// The statement a test checks.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofOrigin {
    /// URI of the file that states it.
    pub uri: String,
    /// Zero-based line it is stated on.
    pub line: u32,
    /// Its name.
    pub definition: String,
}

/// The declaration of one test, for the systems that may have written it.
pub struct TestDeclaration<'a> {
    /// The test file's syntax tree.
    tree: &'a Tree,
    /// Its text.
    source: &'a str,
    /// A zero-based line of the declaration.
    line: u32,
    /// The folder the test file is in.
    pub folder: PathBuf,
}

/// Reads something from an attribute's syntax node.
pub type ReadAttribute = fn(Node<'_>, &str) -> Option<String>;

/// The statement one system says a test checks; `None` when the test is not its own.
pub type TestOrigin = fn(&TestDeclaration<'_>) -> Result<Option<ProofOrigin>>;

impl TestDeclaration<'_> {
    /// The label the test shows itself under.
    pub fn label(&self) -> Option<String> {
        self.attribute(named_argument)
    }

    /// The first value `found` reads from the declaration's attributes.
    pub fn attribute(&self, found: ReadAttribute) -> Option<String> {
        declaration_attributes(self.tree, self.line)
            .into_iter()
            .find_map(|attributes| first_within(attributes, self.source, found))
    }
}

/// Route `sharplsp/proofOrigin`; `null` when the declaration has no proof origin.
pub fn handle_request(host: &Host, req: Request, parsers: &TsParsers) -> Result<serde_json::Value> {
    let params: ProofOriginParams = serde_json::from_value(req.params)?;
    Ok(serde_json::to_value(handle(&params, parsers, host)?)?)
}

/// The statement behind the test declared at `params`, if any system claims the test.
pub fn handle(
    params: &ProofOriginParams,
    parsers: &TsParsers,
    host: &Host,
) -> Result<Option<ProofOrigin>> {
    let file_path = uri_to_path(&params.uri)?;
    let (source, tree) = parse_file(&file_path, parsers, host)?;
    let Some(folder) = directory_of(&file_path) else {
        return Ok(None);
    };
    let test = TestDeclaration {
        tree: &tree,
        source: &source,
        line: params.line,
        folder,
    };
    let mut origins = TEST_ORIGINS.iter().map(|origin| origin(&test));
    origins.find_map(Result::transpose).transpose()
}

/// Every attribute container attached to the innermost declaration covering `line`.
fn declaration_attributes(tree: &Tree, line: u32) -> Vec<Node<'_>> {
    let Some(row) = usize::try_from(line).ok() else {
        return Vec::new();
    };
    let Some(declaration) = innermost_declaration(tree.root_node(), row) else {
        return Vec::new();
    };
    let mut cursor = declaration.walk();
    declaration
        .named_children(&mut cursor)
        .filter(|child| ATTRIBUTE_CONTAINERS.contains(&child.kind()))
        .collect()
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

/// What `found` reads from `node` itself, else from its first descendant that has it.
fn first_within(node: Node<'_>, source: &str, found: ReadAttribute) -> Option<String> {
    found(node, source).or_else(|| {
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .find_map(|child| first_within(child, source, found))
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

#[cfg(test)]
#[path = "proof_origin_tests.rs"]
mod tests;
