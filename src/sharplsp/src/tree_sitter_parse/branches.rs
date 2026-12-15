//! Every branch of a C# conditional as code. Implements [SHARPLSP-ARCHITECTURE-SYNTAX-BRANCHES].
//!
//! The grammar parses the first branch of `#if … #elif … #else … #endif` and hands
//! the rest over as one opaque `preproc_else` token. Which branch a project builds
//! is the compiler's to know, and in a multi-targeted file it is as often the last,
//! so an outline of the first alone hides live code. The file is therefore parsed
//! again with the directive lines left out of the parser's included ranges: every
//! branch is then code, at its own position.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use tree_sitter::{Node, Parser, Point, Range, Tree};

/// Parse `source` with every branch of its conditionals as code. A conditional whose
/// branches make no one program together, each opening the same declaration, is read as
/// its first branch alone, and so is the whole file when that does not mend it: a tree
/// without an error is worth more than one that holds every branch.
///
/// Each parse starts from the one before it, so it pays only for the rows it was newly
/// shown or denied.
pub(super) fn parse_all(parser: &mut Parser, source: &str) -> Result<Tree> {
    let first = parse_first(parser, source)?;
    let mut hidden = Directives::default();
    let mut tree = first.clone();
    while hidden.find(tree.root_node()) {
        tree = parse_without(parser, source, &hidden.rows, &tree)?;
    }
    if !tree.root_node().has_error() || first.root_node().has_error() {
        return Ok(tree);
    }
    let broken = error_rows(tree.root_node());
    hidden.drop_later_branches(first.root_node(), &broken);
    let mended = parse_without(parser, source, &hidden.rows, &tree)?;
    Ok(if mended.root_node().has_error() {
        first
    } else {
        mended
    })
}

/// Parse `source` as the grammar reads it: the first branch of each conditional as
/// code, every directive a node of its own.
pub(super) fn parse_first(parser: &mut Parser, source: &str) -> Result<Tree> {
    parsed(parser, source, None)
}

/// One parse of what `parser` is shown of `source`.
fn parsed(parser: &mut Parser, source: &str, old: Option<&Tree>) -> Result<Tree> {
    parser
        .parse(source, old)
        .context("tree-sitter parse returned None")
}

/// Parse `source` as if its `hidden` rows were not there. `shown` is the tree of the same
/// `source` with other rows hidden.
fn parse_without(
    parser: &mut Parser,
    source: &str,
    hidden: &BTreeSet<usize>,
    shown: &Tree,
) -> Result<Tree> {
    let visible = visible_ranges(source, hidden);
    if visible.is_empty() {
        return parser.parse("", None).context("nothing is left to parse");
    }
    parser
        .set_included_ranges(&visible)
        .context("visible rows are not in document order")?;
    parsed(parser, source, Some(shown))
}

/// The rows of the conditional directives found so far.
#[derive(Default)]
struct Directives {
    /// Rows the parser is not shown.
    rows: BTreeSet<usize>,
}

impl Directives {
    /// Add the directives `root` still shows. Whether any of them holds a branch back,
    /// so that hiding it shows more code.
    fn find(&mut self, root: Node<'_>) -> bool {
        let directives = nodes(root, |node| {
            matches!(node.kind(), "preproc_if" | "preproc_else" | "preproc_endif")
        });
        let holds_back = directives.iter().any(|node| node.kind() == "preproc_else");
        if holds_back {
            let found = directives.iter().map(|node| node.start_position().row);
            self.rows.extend(found);
        }
        holds_back
    }

    /// Hide every later branch of `first`, the tree that still holds each as one token,
    /// that a `broken` stretch of rows touches.
    fn drop_later_branches(&mut self, first: Node<'_>, broken: &[(usize, usize)]) {
        for node in nodes(first, |node| node.kind() == "preproc_else") {
            let (start, end) = (node.start_position().row, node.end_position().row);
            if broken.iter().any(|(from, to)| *from <= end && start <= *to) {
                self.rows.extend(start..end);
            }
        }
    }
}

/// The first and last row of everything in `root` that did not parse.
fn error_rows(root: Node<'_>) -> Vec<(usize, usize)> {
    nodes(root, |node| node.is_error() || node.is_missing())
        .into_iter()
        .map(|node| (node.start_position().row, node.end_position().row))
        .collect()
}

/// The topmost nodes of `root` that `wanted` accepts.
fn nodes<'tree>(root: Node<'tree>, wanted: impl Fn(Node<'tree>) -> bool) -> Vec<Node<'tree>> {
    let mut found = Vec::new();
    let mut cursor = root.walk();
    loop {
        let hit = wanted(cursor.node());
        if hit {
            found.push(cursor.node());
        }
        if !hit && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

/// The stretches of `source` between its `hidden` rows.
fn visible_ranges(source: &str, hidden: &BTreeSet<usize>) -> Vec<Range> {
    let mut ranges: Vec<Range> = Vec::new();
    let mut byte = 0;
    for (row, line) in source.split_inclusive('\n').enumerate() {
        let (start, end) = (byte, byte + line.len());
        byte = end;
        if hidden.contains(&row) {
            continue;
        }
        let end_point = if line.ends_with('\n') {
            Point::new(row + 1, 0)
        } else {
            Point::new(row, line.len())
        };
        match ranges.last_mut() {
            Some(last) if last.end_byte == start => {
                last.end_byte = end;
                last.end_point = end_point;
            }
            _ => ranges.push(Range {
                start_byte: start,
                end_byte: end,
                start_point: Point::new(row, 0),
                end_point,
            }),
        }
    }
    ranges
}

#[cfg(test)]
#[path = "branches_tests.rs"]
mod tests;
