//! Custom `sharplsp/sortMembers` request handler.
//!
//! Reorders members of a type declaration (class, struct, interface, enum,
//! record) in-place using tree-sitter. Sort hierarchy is configurable:
//! Accessibility → Category → Alphabetical by default.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::debug;
use tree_sitter::Node;

use crate::paths::uri_to_path;
use crate::tree_sitter_parse::{TsParsers, parse_file_directives};
use crate::utils::usize_to_u32;

mod blocks;
mod edits;
use blocks::{Blocks, End};
use edits::build_edits;

/// Request params for `sharplsp/sortMembers`.
#[derive(Debug, Deserialize)]
pub struct SortMembersParams {
    /// Document URI to sort.
    pub uri: String,
    /// Range covering the type declaration.
    pub range: SortRange,
    /// Sort configuration from the client.
    #[serde(rename = "sortConfig")]
    pub sort_config: SortConfig,
}

/// Range identifying the type declaration to sort.
#[derive(Debug, Deserialize)]
pub struct SortRange {
    /// Start position of the range.
    pub start: SortPosition,
    /// End position of the range.
    pub end: SortPosition,
}

/// Position within a file.
#[derive(Debug, Deserialize)]
pub struct SortPosition {
    /// Zero-based line number.
    pub line: u32,
    /// Zero-based column offset.
    pub character: u32,
}

/// Sort configuration from the client.
#[derive(Debug, Deserialize)]
pub struct SortConfig {
    /// Ordered list of sort criteria (e.g. accessibility, category, alphabetical).
    pub hierarchy: Vec<String>,
    /// Accessibility modifier ordering.
    #[serde(rename = "accessibilityOrder")]
    pub accessibility_order: Vec<String>,
    /// Member category ordering.
    #[serde(rename = "categoryOrder")]
    pub category_order: Vec<String>,
}

/// Response for `sharplsp/sortMembers`.
#[derive(Debug, Serialize)]
pub struct SortMembersResponse {
    /// Text edits that reorder the members.
    pub edits: Vec<TextEdit>,
}

/// A text edit to apply.
#[derive(Debug, Serialize)]
pub struct TextEdit {
    /// Range to replace.
    pub range: EditRange,
    /// Replacement text.
    #[serde(rename = "newText")]
    pub new_text: String,
}

/// Range for a text edit.
#[derive(Debug, Serialize)]
pub struct EditRange {
    /// Start of the range.
    pub start: EditPosition,
    /// End of the range.
    pub end: EditPosition,
}

/// Position for a text edit.
#[derive(Debug, Serialize)]
pub struct EditPosition {
    /// Zero-based line number.
    pub line: u32,
    /// Zero-based column offset.
    pub character: u32,
}

/// Handle the `sharplsp/sortMembers` request.
///
/// Reads the live buffer for open documents — sorting the on-disk text while
/// the user has unsaved edits would splice members at stale offsets and
/// corrupt the file. [GitHub #110]
pub fn handle(
    params: &SortMembersParams,
    parsers: &TsParsers,
    host: &crate::host_state::Host,
) -> Result<SortMembersResponse> {
    let file_path = uri_to_path(&params.uri)?;
    let (source, tree) = parse_file_directives(&file_path, parsers, host)?;

    let type_node = find_type_at_range(tree.root_node(), &params.range)
        .context("no type declaration at the given range")?;

    let members = collect_members(type_node, source.as_bytes());
    if members.len() < 2 {
        return Ok(SortMembersResponse { edits: vec![] });
    }

    let sorted = sort_member_infos(&members, &params.sort_config);
    if sorted == members.iter().map(|m| m.index).collect::<Vec<_>>() {
        debug!("sharplsp/sortMembers: already sorted");
        return Ok(SortMembersResponse { edits: vec![] });
    }

    let edits = build_edits(&members, &sorted, &source, &params.sort_config);
    debug!("sharplsp/sortMembers: {} edits generated", edits.len());
    Ok(SortMembersResponse { edits })
}

/// A member extracted from the type body.
struct MemberInfo {
    /// Position of this member among its siblings.
    index: usize,
    /// Identifier name of the member.
    name: String,
    /// Sort category (e.g. "field", "method", "constructor").
    category: String,
    /// Accessibility modifier (e.g. "public", "private").
    access: Option<String>,
    /// Byte offset where the member's leading trivia starts.
    trivia_byte: usize,
    /// Byte offset where the member ends.
    end_byte: usize,
    /// End row of the member in the source.
    end_row: u32,
    /// End column of the member in the source.
    end_col: u32,
}

/// Find the type declaration node at the given range.
fn find_type_at_range<'a>(root: Node<'a>, range: &SortRange) -> Option<Node<'a>> {
    let mut cursor = root.walk();
    find_type_recursive(&mut cursor, range)
}

/// Recursively search for a type declaration node matching the range.
fn find_type_recursive<'a>(
    cursor: &mut tree_sitter::TreeCursor<'a>,
    range: &SortRange,
) -> Option<Node<'a>> {
    loop {
        let node = cursor.node();
        if is_type_node(&node) && node_matches_range(&node, range) {
            return Some(node);
        }
        if cursor.goto_first_child() {
            if let Some(found) = find_type_recursive(cursor, range) {
                return Some(found);
            }
            let _ = cursor.goto_parent();
        }
        if !cursor.goto_next_sibling() {
            return None;
        }
    }
}

/// Return true if the node is a type declaration (class, struct, etc.).
fn is_type_node(node: &Node<'_>) -> bool {
    matches!(
        node.kind(),
        "class_declaration"
            | "struct_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "union_declaration"
    )
}

/// Return true if the node's position matches the given range.
fn node_matches_range(node: &Node<'_>, range: &SortRange) -> bool {
    let start = node.start_position();
    let end = node.end_position();
    // Match by start position; end line must be within range.
    usize_to_u32(start.row) == range.start.line
        && usize_to_u32(start.column) == range.start.character
        && usize_to_u32(end.row) >= range.start.line
        && usize_to_u32(end.row) <= range.end.line
}

/// Collect the members of a type body that can move, each with what leads to it: the
/// comments and directives since the member before it. A block that holds members is
/// itself one member, sorting as the first it holds, unless it opens inside a member,
/// which it then belongs to. In an enum a block leads to the member after it instead:
/// the comma that parts the two is inside the block. Implements [SE-CONTEXT-SORT-DIRECTIVES].
fn collect_members(type_node: Node<'_>, source: &[u8]) -> Vec<MemberInfo> {
    let parent = find_body_node(type_node).unwrap_or(type_node);
    let blocks = Blocks::of(parent, source);
    let comma_separated = parent.kind() == "enum_member_declaration_list";
    let mut members = Vec::new();
    let mut lead = parent.start_byte();
    let mut cursor = parent.walk();
    for (index, child) in parent.children(&mut cursor).enumerate() {
        if child.start_byte() < lead || (comma_separated && blocks.hold(child.start_byte())) {
            continue;
        }
        if matches!(child.kind(), "{" | ",") {
            lead = child.end_byte();
        } else if let Some(category) = member_category(&child, source) {
            let end = blocks.end_of(child, source);
            members.push(member_info(child, category, index, (lead, end), source));
            lead = end.byte;
        }
    }
    members
}

/// `node` as a member of `category` that moves with all of `span`.
fn member_info(
    node: Node<'_>,
    category: &str,
    index: usize,
    span: (usize, End),
    source: &[u8],
) -> MemberInfo {
    let (trivia_byte, end) = span;
    MemberInfo {
        index,
        name: extract_member_name(&node, source).unwrap_or_default(),
        category: category.to_string(),
        access: extract_access_modifiers(&node, source),
        trivia_byte,
        end_byte: end.byte,
        end_row: usize_to_u32(end.point.row),
        end_col: usize_to_u32(end.point.column),
    }
}

/// Find the `declaration_list` or `enum_member_declaration_list` body node.
fn find_body_node(type_node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = type_node.walk();
    let is_body = |child: &Node<'_>| {
        child.kind() == "declaration_list" || child.kind() == "enum_member_declaration_list"
    };

    type_node.children(&mut cursor).find(is_body)
}

/// Check whether a node's modifier list contains a specific keyword.
fn has_modifier(node: &Node<'_>, source: &[u8], modifier: &str) -> bool {
    let mut cursor = node.walk();

    node.children(&mut cursor).any(|child| {
        child.kind() == "modifier" && child.utf8_text(source).is_ok_and(|text| text == modifier)
    })
}

/// Map tree-sitter node kinds to sort categories.
fn member_category(node: &Node<'_>, source: &[u8]) -> Option<&'static str> {
    match node.kind() {
        "field_declaration" => {
            if has_modifier(node, source, "const") {
                Some("constant")
            } else {
                Some("field")
            }
        }
        "constructor_declaration" => Some("constructor"),
        "destructor_declaration" => Some("finalizer"),
        "delegate_declaration" => Some("delegate"),
        "event_declaration" | "event_field_declaration" => Some("event"),
        "enum_declaration" => Some("enum"),
        "interface_declaration" => Some("interface"),
        "property_declaration" => Some("property"),
        "indexer_declaration" => Some("indexer"),
        "operator_declaration" | "conversion_operator_declaration" => Some("operator"),
        "method_declaration" => Some("method"),
        "struct_declaration" | "union_declaration" => Some("struct"),
        "class_declaration" | "record_declaration" => Some("class"),
        "enum_member_declaration" => Some("constant"),
        _ => None,
    }
}

/// Extract the identifier name from a member declaration node.
fn extract_member_name(node: &Node<'_>, source: &[u8]) -> Option<String> {
    // Direct name field (class, method, property, constructor, etc.)
    if let Some(name_node) = node.child_by_field_name("name") {
        return name_node.utf8_text(source).ok().map(String::from);
    }
    // field_declaration: name is inside variable_declaration > variable_declarator
    if node.kind() == "field_declaration" {
        return variable_declarator_name(node, source);
    }
    None
}

/// Extract the name from a `variable_declaration`'s first `variable_declarator`.
///
/// Shared by C# declarations whose name lives in a nested
/// `variable_declaration > variable_declarator` (e.g. `field_declaration`,
/// `event_field_declaration`) rather than a direct `name` field.
pub(crate) fn variable_declarator_name(node: &Node<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "variable_declaration" {
            let mut inner = child.walk();
            for declarator in child.children(&mut inner) {
                if declarator.kind() == "variable_declarator" {
                    return declarator
                        .child_by_field_name("name")
                        .and_then(|n| n.utf8_text(source).ok())
                        .map(String::from);
                }
            }
        }
    }
    None
}

/// Extract the accessibility modifier(s) from a member declaration node.
///
/// Collects the C# access modifiers (`public`, `private`, `protected`,
/// `internal`) declared on `node`, in source order, joined by a space.
pub(crate) fn extract_access_modifiers(node: &Node<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    let mut parts: Vec<&str> = Vec::new();
    for child in node.children(&mut cursor) {
        if child.kind() == "modifier"
            && let Ok(text) = child.utf8_text(source)
            && matches!(text, "public" | "private" | "protected" | "internal")
        {
            parts.push(text);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

/// Sort members according to the hierarchy config.
/// Returns indices in the original order that represent the sorted order.
fn sort_member_infos(members: &[MemberInfo], config: &SortConfig) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..members.len()).collect();

    indices.sort_by(|&a_idx, &b_idx| {
        let (Some(a_member), Some(b_member)) = (members.get(a_idx), members.get(b_idx)) else {
            return std::cmp::Ordering::Equal;
        };

        for criterion in &config.hierarchy {
            let cmp = match criterion.as_str() {
                "accessibility" => {
                    let a_pri =
                        access_priority(a_member.access.as_deref(), &config.accessibility_order);
                    let b_pri =
                        access_priority(b_member.access.as_deref(), &config.accessibility_order);
                    a_pri.cmp(&b_pri)
                }
                "category" => {
                    let a_pri = category_priority(&a_member.category, &config.category_order);
                    let b_pri = category_priority(&b_member.category, &config.category_order);
                    a_pri.cmp(&b_pri)
                }
                "alphabetical" => a_member
                    .name
                    .to_lowercase()
                    .cmp(&b_member.name.to_lowercase()),
                _ => std::cmp::Ordering::Equal,
            };
            if cmp != std::cmp::Ordering::Equal {
                return cmp;
            }
        }
        std::cmp::Ordering::Equal
    });

    indices
        .iter()
        .filter_map(|&idx| members.get(idx).map(|m| m.index))
        .collect()
}

/// Return the priority index of an accessibility modifier within the config order.
fn access_priority(access: Option<&str>, order: &[String]) -> usize {
    match access {
        Some(a) => order.iter().position(|o| o == a).unwrap_or(order.len()),
        None => order.len(),
    }
}

/// Return the priority index of a member category within the config order.
fn category_priority(category: &str, order: &[String]) -> usize {
    order
        .iter()
        .position(|o| o == category)
        .unwrap_or(order.len())
}

/// Check if two adjacent sorted members belong to different groups.
/// Returns true when a blank line separator should be inserted.
fn groups_differ(a: &MemberInfo, b: &MemberInfo, config: &SortConfig) -> bool {
    for criterion in &config.hierarchy {
        match criterion.as_str() {
            "accessibility" => {
                let a_pri = access_priority(a.access.as_deref(), &config.accessibility_order);
                let b_pri = access_priority(b.access.as_deref(), &config.accessibility_order);
                if a_pri != b_pri {
                    return true;
                }
            }
            "category" => {
                let a_pri = category_priority(&a.category, &config.category_order);
                let b_pri = category_priority(&b.category, &config.category_order);
                if a_pri != b_pri {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
#[path = "sort_members_tests.rs"]
mod tests;
