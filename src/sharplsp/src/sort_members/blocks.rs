//! Where the directive blocks of a type body start and end, so that a reorder never
//! parts a directive from the one it pairs with. Implements [SE-CONTEXT-SORT-DIRECTIVES].

use tree_sitter::{Node, Point};

/// A place in the source where a unit of the body ends.
#[derive(Clone, Copy)]
pub(super) struct End {
    /// Byte offset.
    pub(super) byte: usize,
    /// Row and byte column.
    pub(super) point: Point,
}

impl End {
    /// Where the text of `node` ends, its trailing line break left out.
    fn of(node: Node<'_>, source: &[u8]) -> Self {
        let held = node.utf8_text(source).unwrap_or_default();
        let text = held.trim_end().len();
        if text == held.len() {
            return Self {
                byte: node.end_byte(),
                point: node.end_position(),
            };
        }
        // Only a directive holds its line break, and a directive is one line.
        let start = node.start_position();
        Self {
            byte: node.start_byte() + text,
            point: Point::new(start.row, start.column + text),
        }
    }
}

/// The spans of every `#if … #endif` and `#region … #endregion`, at any depth.
pub(super) struct Blocks(Vec<(usize, End)>);

impl Blocks {
    /// The blocks of `body`. One that never closes runs to the end of the body.
    pub(super) fn of(body: Node<'_>, source: &[u8]) -> Self {
        let mut directives = Vec::new();
        collect_directives(body, &mut directives);
        let mut open = Vec::new();
        let mut blocks = Vec::new();
        for node in directives {
            if matches!(node.kind(), "preproc_if" | "preproc_region") {
                open.push(node.start_byte());
            } else if let Some(start) = open.pop() {
                blocks.push((start, End::of(node, source)));
            }
        }
        let rest = End::of(body, source);
        blocks.extend(open.into_iter().map(|start| (start, rest)));
        Self(blocks)
    }

    /// Whether the node starting at `byte` is inside a block.
    pub(super) fn hold(&self, byte: usize) -> bool {
        self.0
            .iter()
            .any(|(start, end)| *start < byte && byte < end.byte)
    }

    /// Where the unit `node` starts ends: past every block it is in or that opens inside it.
    pub(super) fn end_of(&self, node: Node<'_>, source: &[u8]) -> End {
        let own = End::of(node, source);
        self.0
            .iter()
            .filter(|(start, end)| *start < own.byte && own.byte < end.byte)
            .map(|(_, end)| *end)
            .fold(
                own,
                |last, end| if end.byte > last.byte { end } else { last },
            )
    }
}

/// The directives of `node` that open or close a block, in document order.
fn collect_directives<'tree>(node: Node<'tree>, found: &mut Vec<Node<'tree>>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "preproc_if" | "preproc_region" | "preproc_endif" | "preproc_endregion" => {
                found.push(child);
            }
            _ => collect_directives(child, found),
        }
    }
}
