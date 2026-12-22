//! Tests that name a law: `[VerifiesLaw("...")]` and `[LeanLaw("...")]`, paired with
//! `[LeanVectors]`, link F# and C# xUnit tests to theorems through the laws manifest
//! ([wieslawsoltes/LeanTesting](https://github.com/wieslawsoltes/LeanTesting)).
//! Implements [VERIFY-UI-TEST-EXPLORER] and [VERIFY-ADAPTERS-LEANTESTING].

use std::path::{Path, PathBuf};

use anyhow::Result;
use tree_sitter::Node;

use super::project::{Law, SETTINGS_FILE, read_laws, read_settings, theorem_line};
use crate::paths::{directory_of, find_upward, native_path_to_uri, resolve_within};
use crate::proof_origin::{ProofOrigin, TestDeclaration};

/// Attribute names that bind a test or method to a Lean theorem.
const LAW_ATTRIBUTES: [&str; 4] = [
    "VerifiesLaw",
    "VerifiesLawAttribute",
    "LeanLaw",
    "LeanLawAttribute",
];

/// The theorem the test's law attribute names.
pub fn test_origin(test: &TestDeclaration<'_>) -> Result<Option<ProofOrigin>> {
    let found = test.attribute(law_attribute).and_then(|law| {
        let (root, manifest) = find_laws_manifest(&test.folder)?;
        Some((root, match_law(&laws_in(&manifest)?, &law)?.clone()))
    });
    let Some((root, law)) = found else {
        return Ok(None);
    };
    let Some(lean_file) = resolve_within(&root, &law.lean_file) else {
        tracing::warn!(file = %law.lean_file, "refusing LeanTesting leanFile outside root");
        return Ok(None);
    };
    Ok(Some(ProofOrigin {
        uri: native_path_to_uri(&lean_file)?,
        line: theorem_line(&lean_file, &law.theorem).unwrap_or(0),
        definition: law.theorem,
    }))
}

/// The laws in the manifest at `path`, warning (never failing silently) when it is unreadable.
fn laws_in(path: &Path) -> Option<Vec<Law>> {
    read_laws(path)
        .inspect_err(|error| {
            tracing::warn!(path = %path.display(), %error, "unreadable LeanTesting laws manifest");
        })
        .ok()
}

/// Locate `(root_dir, laws_manifest_path)` walking upward from `dir`.
fn find_laws_manifest(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    if let Some(config_path) = find_upward(dir, SETTINGS_FILE) {
        let root_dir = directory_of(&config_path)?;
        let settings = read_settings(&config_path)
            .inspect_err(|error| {
                tracing::warn!(path = %config_path.display(), %error, "unreadable LeanTesting settings");
            })
            .unwrap_or_default();
        if let Some(manifest) = resolve_within(&root_dir, &settings.laws_manifest) {
            return Some((root_dir, manifest));
        }
    }
    let direct = find_upward(dir, "laws-manifest.json")?;
    Some((directory_of(&direct)?, direct))
}

/// The manifest law named exactly, else the only one a catalog suffix fits: an
/// ambiguous suffix navigates nowhere rather than guess ([VERIFY-INVARIANTS-SOUNDNESS]).
fn match_law<'a>(laws: &'a [Law], wanted: &str) -> Option<&'a Law> {
    let normalized = wanted.strip_prefix("LeanLaws.").unwrap_or(wanted);
    if let Some(exact) = laws.iter().find(|law| law.theorem == normalized) {
        return Some(exact);
    }
    let suffix = format!(".{normalized}");
    let mut fits = laws.iter().filter(|law| law.theorem.ends_with(&suffix));
    match (fits.next(), fits.next()) {
        (Some(only), None) => Some(only),
        (Some(_), Some(_)) => {
            tracing::info!(law = normalized, "ambiguous LeanTesting law name");
            None
        }
        _ => None,
    }
}

/// The law a `[VerifiesLaw(...)]` or `[LeanLaw(...)]` attribute node names.
fn law_attribute(node: Node<'_>, source: &str) -> Option<String> {
    (node.kind() == "attribute")
        .then(|| extract_law_attribute(node, source))
        .flatten()
}

/// Extract the law string or `LeanLaws.*` identifier from a C# or F# `attribute` node.
fn extract_law_attribute(attr: Node<'_>, source: &str) -> Option<String> {
    let name_node = attr
        .child_by_field_name("name")
        .or_else(|| attr.named_child(0))?;
    let name_text = name_node.utf8_text(source.as_bytes()).ok()?.trim();
    let short_attr = name_text.rsplit('.').next().unwrap_or(name_text);
    if !LAW_ATTRIBUTES.contains(&short_attr) {
        return None;
    }
    first_law_argument(attr, source)
}

/// First string literal or qualified `LeanLaws.*` identifier inside an attribute's arguments.
fn first_law_argument(attr: Node<'_>, source: &str) -> Option<String> {
    let mut cursor = attr.walk();
    for child in attr.named_children(&mut cursor).skip(1) {
        if let Some(arg) = find_law_value(child, source) {
            return Some(arg);
        }
    }
    None
}

/// Extract a quoted string literal or `LeanLaws.*` reference from an argument subtree.
fn find_law_value(node: Node<'_>, source: &str) -> Option<String> {
    let text = node.utf8_text(source.as_bytes()).ok()?.trim();
    match node.kind() {
        "string_literal" | "const" => {
            let unquoted = text.strip_prefix('"')?.strip_suffix('"')?;
            (!unquoted.is_empty()).then(|| unquoted.to_owned())
        }
        "member_access_expression"
        | "dot_expression"
        | "long_identifier_or_op"
        | "long_identifier" => text.contains('.').then(|| text.to_owned()),
        _ => {
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .find_map(|child| find_law_value(child, source))
        }
    }
}
