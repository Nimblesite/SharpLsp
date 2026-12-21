//! Custom `sharplsp/proofOrigin` request: the Muro equation or Lean 4 theorem a
//! generated or differential test checks.
//!
//! - **Muro (`v0.28.23`):** `--backend fsharp-test` and `--backend csharp-test`
//!   emit xUnit facts with `DisplayName = "<file>.muro:<line> <def>"`
//!   ([manual/fsharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/fsharp-test.md),
//!   [manual/csharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/csharp-test.md)).
//! - **`LeanTesting`:** `[VerifiesLaw("...")]` / `[LeanLaw("...")]` attributes
//!   paired with `[LeanVectors]` link F# and C# xUnit tests to Lean 4 theorems
//!   via `leantesting.json` (`lawsManifest`) and `laws-manifest.json`
//!   (`laws[].theorem`, `laws[].leanFile`)
//!   ([wieslawsoltes/LeanTesting](https://github.com/wieslawsoltes/LeanTesting)).
//!
//! Go to Proof Definition reads attributes from the concrete syntax tree of the
//! test's declaration, never from raw regexes. A passing generated or
//! conformance test never counts as a formal proof ([VERIFY-INVARIANTS-SOUNDNESS]).
//!
//! Implements [VERIFY-UI-TEST-EXPLORER] and [VERIFY-ADAPTERS-LEANTESTING].

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Result;
use lsp_server::Request;
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Tree};

use crate::host_state::Host;
use crate::paths::{directory_of, find_upward, native_path_to_uri, resolve_within, uri_to_path};
use crate::tree_sitter_parse::{TsParsers, parse_file};

/// Cap synchronous proof-origin reads at 4 MiB so hostile manifests cannot OOM the host.
const MAX_PROOF_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// C# methods and F# `let` bindings: the declarations a test attribute decorates.
const DECLARATIONS: [&str; 2] = ["method_declaration", "declaration_expression"];

/// C# `[...]` lists and F# `[<...>]` sets: where a declaration's attributes live.
const ATTRIBUTE_CONTAINERS: [&str; 2] = ["attribute_list", "attributes"];

/// The named attribute argument Muro writes its label into.
const DISPLAY_NAME: &str = "DisplayName";

/// `LeanTesting` attribute names that bind a test or method to a Lean theorem.
const LAW_ATTRIBUTES: [&str; 4] = [
    "VerifiesLaw",
    "VerifiesLawAttribute",
    "LeanLaw",
    "LeanLawAttribute",
];

/// Request params for `sharplsp/proofOrigin`: a test's declaration.
#[derive(Debug, Deserialize)]
pub struct ProofOriginParams {
    /// URI of the generated F# or C# test file.
    pub uri: String,
    /// Zero-based line inside the test's declaration (its name or an attribute).
    pub line: u32,
}

/// The Muro equation or Lean 4 theorem a test checks.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofOrigin {
    /// URI of the `.muro` book or `.lean` proof file.
    pub uri: String,
    /// Zero-based line of the equation or theorem.
    pub line: u32,
    /// The Muro definition's name or Lean theorem's fully qualified name.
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

/// Subset of `leantesting.json` needed to locate `laws-manifest.json`
/// (<https://github.com/wieslawsoltes/LeanTesting/blob/main/leantesting.json>).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeanTestingConfig {
    /// Path to `laws-manifest.json`, relative to `leantesting.json`'s directory.
    #[serde(default)]
    laws_manifest: Option<String>,
}

/// Subset of `laws-manifest.json`
/// (<https://github.com/wieslawsoltes/LeanTesting/blob/main/lean/generated/laws-manifest.json>).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LawsManifest {
    /// Declared Lean theorems linked to .NET code and tests.
    #[serde(default)]
    laws: Vec<LawManifestEntry>,
}

/// One law entry inside `laws-manifest.json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LawManifestEntry {
    /// Fully qualified Lean theorem name (e.g. `LeanTestingExample.Clamp.clamp_within`).
    theorem: String,
    /// Path to the `.lean` file relative to the `leantesting.json` root.
    lean_file: String,
}

/// Route `sharplsp/proofOrigin`; `null` when the declaration has no proof origin.
pub fn handle_request(host: &Host, req: Request, parsers: &TsParsers) -> Result<serde_json::Value> {
    let params: ProofOriginParams = serde_json::from_value(req.params)?;
    Ok(serde_json::to_value(handle(&params, parsers, host)?)?)
}

/// The Muro equation or Lean theorem behind the test declared at `params`, if any.
pub fn handle(
    params: &ProofOriginParams,
    parsers: &TsParsers,
    host: &Host,
) -> Result<Option<ProofOrigin>> {
    let file_path = uri_to_path(&params.uri)?;
    let (source, tree) = parse_file(&file_path, parsers, host)?;
    let Some(dir) = directory_of(&file_path) else {
        return Ok(None);
    };
    if let Some(origin) = resolve_muro_origin(&tree, &source, params.line, &dir, &params.uri)? {
        return Ok(Some(origin));
    }
    resolve_leantesting_origin(&tree, &source, params.line, &dir)
}

/// Resolve a Muro `DisplayName = "<file>.muro:<line> <def>"` origin, if present.
fn resolve_muro_origin(
    tree: &Tree,
    source: &str,
    line: u32,
    dir: &Path,
    test_uri: &str,
) -> Result<Option<ProofOrigin>> {
    let Some(label) = attribute_value_at(tree, source, line, named_argument) else {
        return Ok(None);
    };
    let Some(muro) = parse_label(&label) else {
        return Ok(None);
    };
    let Some(book) = find_upward(dir, muro.file) else {
        tracing::debug!(test = %test_uri, "proof origin label names a book that does not exist");
        return Ok(None);
    };
    Ok(Some(ProofOrigin {
        uri: native_path_to_uri(&book)?,
        line: muro.line.saturating_sub(1),
        definition: muro.definition.to_owned(),
    }))
}

/// Resolve a `LeanTesting` `[VerifiesLaw("...")]` / `[LeanLaw("...")]` theorem.
fn resolve_leantesting_origin(
    tree: &Tree,
    source: &str,
    line: u32,
    dir: &Path,
) -> Result<Option<ProofOrigin>> {
    let Some(law_name) = attribute_value_at(tree, source, line, law_attribute) else {
        return Ok(None);
    };
    let Some((root_dir, manifest_path)) = find_laws_manifest(dir) else {
        return Ok(None);
    };
    let Some(manifest) = read_laws_manifest(&manifest_path) else {
        return Ok(None);
    };
    let Some(entry) = match_law(&manifest.laws, &law_name) else {
        return Ok(None);
    };
    let Some(lean_path) = resolve_within(&root_dir, &entry.lean_file) else {
        tracing::warn!(file = %entry.lean_file, "refusing LeanTesting leanFile outside root");
        return Ok(None);
    };
    let theorem_line = find_lean_theorem_line(&lean_path, &entry.theorem).unwrap_or(0);
    Ok(Some(ProofOrigin {
        uri: native_path_to_uri(&lean_path)?,
        line: theorem_line,
        definition: entry.theorem.clone(),
    }))
}

/// Read a UTF-8 file up to [`MAX_PROOF_FILE_BYTES`], refusing oversized files.
fn read_bounded_string(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    let _ = file.take(MAX_PROOF_FILE_BYTES + 1).read_to_end(&mut buf)?;
    anyhow::ensure!(
        u64::try_from(buf.len()).unwrap_or(u64::MAX) <= MAX_PROOF_FILE_BYTES,
        "proof file exceeds {MAX_PROOF_FILE_BYTES} bytes"
    );
    Ok(String::from_utf8(buf)?)
}

/// Parse `laws-manifest.json`, warning (never failing silently) when it is unreadable.
fn read_laws_manifest(path: &Path) -> Option<LawsManifest> {
    let parsed =
        read_bounded_string(path).and_then(|text| Ok(serde_json::from_str::<LawsManifest>(&text)?));
    parsed
        .inspect_err(|error| {
            tracing::warn!(path = %path.display(), %error, "unreadable LeanTesting laws manifest");
        })
        .ok()
}

/// Locate `(root_dir, laws_manifest_path)` walking upward from `dir`.
fn find_laws_manifest(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    if let Some(config_path) = find_upward(dir, "leantesting.json") {
        let root_dir = directory_of(&config_path)?;
        let config = read_bounded_string(&config_path)
            .ok()
            .and_then(|text| serde_json::from_str::<LeanTestingConfig>(&text).ok())
            .unwrap_or_default();
        let rel = config
            .laws_manifest
            .as_deref()
            .unwrap_or("laws-manifest.json");
        if let Some(manifest) = resolve_within(&root_dir, rel) {
            return Some((root_dir, manifest));
        }
    }
    let direct = find_upward(dir, "laws-manifest.json")?;
    Some((directory_of(&direct)?, direct))
}

/// The manifest law named exactly, else the only one a catalog suffix fits: an
/// ambiguous suffix navigates nowhere rather than guess ([VERIFY-INVARIANTS-SOUNDNESS]).
fn match_law<'a>(laws: &'a [LawManifestEntry], wanted: &str) -> Option<&'a LawManifestEntry> {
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

/// Zero-based line of `theorem <name>` or `lemma <name>` in a `.lean` file, ignoring comments.
fn find_lean_theorem_line(lean_path: &Path, full_theorem: &str) -> Option<u32> {
    let short_name = full_theorem.rsplit('.').next().unwrap_or(full_theorem);
    let content = read_bounded_string(lean_path).ok()?;
    let mut block_depth = 0usize;
    for (idx, line) in content.lines().enumerate() {
        let code = strip_lean_comments(line, &mut block_depth);
        if line_declares_lean_theorem(&code, full_theorem, short_name) {
            return u32::try_from(idx).ok();
        }
    }
    None
}

/// Strip Lean `--` line comments, nested `/- ... -/` block comments, and string literals.
fn strip_lean_comments(line: &str, block_depth: &mut usize) -> String {
    let mut chars = line.chars().peekable();
    let (mut in_str, mut out) = (false, String::with_capacity(line.len()));
    while let Some(ch) = chars.next() {
        if *block_depth > 0 {
            advance_block_comment(ch, &mut chars, block_depth);
        } else if in_str {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == '"' {
                in_str = false;
            }
        } else if ch == '-' && chars.peek() == Some(&'-') {
            break;
        } else if ch == '/' && chars.peek() == Some(&'-') {
            let _ = chars.next();
            *block_depth += 1;
        } else if ch == '"' {
            in_str = true;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Update nested `/- ... -/` block comment depth for one consumed character.
fn advance_block_comment(
    ch: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    depth: &mut usize,
) {
    if ch == '/' && chars.peek() == Some(&'-') {
        let _ = chars.next();
        *depth += 1;
    } else if ch == '-' && chars.peek() == Some(&'/') {
        let _ = chars.next();
        *depth = depth.saturating_sub(1);
    }
}

/// True when `line` declares `theorem <name>` or `lemma <name>` (short or qualified).
fn line_declares_lean_theorem(line: &str, full_theorem: &str, short_name: &str) -> bool {
    let mut words = line.split_whitespace();
    while let Some(word) = words.next() {
        if word == "theorem" || word == "lemma" {
            let Some(raw) = words.next() else {
                return false;
            };
            let ident = raw.split([':', '(', '{', '[']).next().unwrap_or(raw);
            return ident == short_name
                || ident == full_theorem
                || full_theorem.ends_with(&format!(".{ident}"));
        }
    }
    false
}

/// The first value `found` reads from the attributes of the declaration
/// covering `line`: its `DisplayName`, or its `[VerifiesLaw]`/`[LeanLaw]` law.
fn attribute_value_at(
    tree: &Tree,
    source: &str,
    line: u32,
    found: fn(Node<'_>, &str) -> Option<String>,
) -> Option<String> {
    declaration_attributes(tree, line)
        .into_iter()
        .find_map(|attributes| first_within(attributes, source, found))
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
fn first_within(
    node: Node<'_>,
    source: &str,
    found: fn(Node<'_>, &str) -> Option<String>,
) -> Option<String> {
    found(node, source).or_else(|| {
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .find_map(|child| first_within(child, source, found))
    })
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
