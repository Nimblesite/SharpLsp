//! Member sorting tests for `sharplsp/sortMembers`.

use super::*;

#[test]
fn access_priority_returns_index() {
    let order = vec![
        "public".to_string(),
        "internal".to_string(),
        "private".to_string(),
    ];
    assert_eq!(access_priority(Some("public"), &order), 0);
    assert_eq!(access_priority(Some("internal"), &order), 1);
    assert_eq!(access_priority(Some("private"), &order), 2);
    assert_eq!(access_priority(None, &order), 3);
}

#[test]
fn category_priority_returns_index() {
    let order = vec!["field".to_string(), "method".to_string()];
    assert_eq!(category_priority("field", &order), 0);
    assert_eq!(category_priority("method", &order), 1);
    assert_eq!(category_priority("unknown", &order), 2);
}

#[test]
fn sort_member_infos_sorts_by_hierarchy() {
    let members = vec![
        MemberInfo {
            index: 0,
            name: "Zebra".to_string(),
            category: "method".to_string(),
            access: Some("private".to_string()),
            trivia_byte: 0,
            end_byte: 10,
            end_row: 0,
            end_col: 10,
        },
        MemberInfo {
            index: 1,
            name: "Alpha".to_string(),
            category: "field".to_string(),
            access: Some("public".to_string()),
            trivia_byte: 10,
            end_byte: 20,
            end_row: 1,
            end_col: 10,
        },
    ];
    let config = SortConfig {
        hierarchy: vec![
            "accessibility".to_string(),
            "category".to_string(),
            "alphabetical".to_string(),
        ],
        accessibility_order: vec!["public".to_string(), "private".to_string()],
        category_order: vec!["field".to_string(), "method".to_string()],
    };
    let sorted = sort_member_infos(&members, &config);
    // Public field Alpha should come first.
    assert_eq!(sorted, vec![1, 0]);
}

#[test]
fn member_category_classifies_correctly() {
    // This test would require tree-sitter nodes, so we test the
    // priority functions instead (above). The category mapping is
    // verified in E2E tests.
}

#[test]
fn handle_reorders_out_of_order_members_into_edits() {
    // A class (no modifier, so the declaration starts at column 0) whose
    // members are deliberately out of accessibility/category order. Sorting
    // drives collect_members, member_category, access/variable name
    // extraction, sort_member_infos, build_edits and byte_to_position.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Sample.cs");
    let source = "class Sample\n\
{\n\
private int _field;\n\
public void Beta() { }\n\
public int Alpha { get; set; }\n\
public Sample() { }\n\
private const int Max = 10;\n\
}\n";
    std::fs::write(&file, source).unwrap();

    let params = SortMembersParams {
        uri: crate::paths::path_to_uri(&file.to_string_lossy()).unwrap(),
        range: SortRange {
            start: SortPosition {
                line: 0,
                character: 0,
            },
            end: SortPosition {
                line: 7,
                character: 1,
            },
        },
        sort_config: SortConfig {
            hierarchy: vec![
                "accessibility".to_string(),
                "category".to_string(),
                "alphabetical".to_string(),
            ],
            accessibility_order: vec![
                "public".to_string(),
                "protected".to_string(),
                "internal".to_string(),
                "private".to_string(),
            ],
            category_order: vec![
                "const".to_string(),
                "field".to_string(),
                "constructor".to_string(),
                "property".to_string(),
                "method".to_string(),
            ],
        },
    };

    let response = handle(
        &params,
        &TsParsers::new(),
        &crate::host_state::Host::default(),
    )
    .unwrap();

    assert!(
        !response.edits.is_empty(),
        "out-of-order members must produce reordering edits"
    );
}

#[test]
fn handle_on_single_member_type_makes_no_edits() {
    // Fewer than two members: nothing to reorder.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("One.cs");
    std::fs::write(&file, "class One\n{\n    public int X;\n}\n").unwrap();

    let params = SortMembersParams {
        uri: crate::paths::path_to_uri(&file.to_string_lossy()).unwrap(),
        range: SortRange {
            start: SortPosition {
                line: 0,
                character: 0,
            },
            end: SortPosition {
                line: 3,
                character: 1,
            },
        },
        sort_config: SortConfig {
            hierarchy: vec!["accessibility".to_string()],
            accessibility_order: vec!["public".to_string()],
            category_order: vec!["field".to_string()],
        },
    };

    let response = handle(
        &params,
        &TsParsers::new(),
        &crate::host_state::Host::default(),
    )
    .unwrap();
    assert!(response.edits.is_empty());
}

/// `source` after Sort Members ran on the type that starts at its first line.
fn sorted_source(source: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Sorted.cs");
    std::fs::write(&file, source).unwrap();
    let order = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();
    let params = SortMembersParams {
        uri: crate::paths::path_to_uri(&file.to_string_lossy()).unwrap(),
        range: SortRange {
            start: SortPosition {
                line: 0,
                character: 0,
            },
            end: SortPosition {
                line: u32::MAX,
                character: 0,
            },
        },
        sort_config: SortConfig {
            hierarchy: order(&["accessibility", "category", "alphabetical"]),
            accessibility_order: order(&["public", "protected", "internal", "private"]),
            category_order: order(&["field", "constructor", "property", "method"]),
        },
    };
    let response = handle(
        &params,
        &TsParsers::new(),
        &crate::host_state::Host::default(),
    )
    .unwrap();
    let offset = |at: &EditPosition| {
        let line = usize::try_from(at.line).unwrap();
        source
            .split_inclusive('\n')
            .take(line)
            .map(str::len)
            .sum::<usize>()
            + usize::try_from(at.character).unwrap()
    };
    response.edits.iter().fold(source.to_owned(), |text, edit| {
        let mut text = text;
        text.replace_range(
            offset(&edit.range.start)..offset(&edit.range.end),
            &edit.new_text,
        );
        text
    })
}

/// Every line of `text` that holds something, sorted: what a reorder must preserve.
fn lines_held(text: &str) -> Vec<&str> {
    let mut lines: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines.sort_unstable();
    lines
}

/// Where `needle` starts in `text`.
fn at(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("{needle} is missing from:\n{text}"))
}

/// A conditional block or a region is one unit: a directive is never parted from
/// the directive it pairs with, and no branch loses a member. [SE-CONTEXT-SORT-DIRECTIVES]
#[test]
fn a_directive_block_is_never_taken_apart() {
    let source = "class C
{
    public void Zeta() { }

#if DEBUG
    public void Dbg() { }
#elif TRACE
    public void Trc() { }
#else
    public void Rel() { }
#endif
    public int Alpha() => 2;

#if X
#if Y
    private int _xy;
#endif
    private int _x;
#endif
    private int _b;

    #region Made
    public int Made1;
    private int _made2;
    #endregion
    public int Beta;
}
";
    for source in [source.to_owned(), source.replace('\n', "\r\n")] {
        let sorted = sorted_source(&source);
        assert_ne!(sorted, source, "members out of order are reordered");
        assert_eq!(lines_held(&sorted), lines_held(&source), "nothing is lost");
        let newline = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        for block in [
            "#if DEBUG
    public void Dbg() { }
#elif TRACE
    public void Trc() { }
#else
    public void Rel() { }
#endif",
            "#if X
#if Y
    private int _xy;
#endif
    private int _x;
#endif",
            "    #region Made
    public int Made1;
    private int _made2;
    #endregion",
        ] {
            let block = block.replace('\n', newline);
            assert!(sorted.contains(&block), "split block in:\n{sorted}");
        }
        // A block sorts as the first member it holds.
        let order = ["Beta", "Made1", "Alpha", "Dbg", "Zeta", "_b", "_xy"];
        for (first, then) in order.iter().zip(order.iter().skip(1)) {
            assert!(
                at(&sorted, first) < at(&sorted, then),
                "{first} before {then} in:
{sorted}"
            );
        }
        assert_eq!(
            sorted_source(&sorted),
            sorted,
            "sorting twice changes nothing"
        );
    }
}

/// A block at the end moves as the first member it holds, and one that opens the type or that the
/// type never closes moves nothing out of it. [SE-CONTEXT-SORT-DIRECTIVES]
#[test]
fn a_block_at_either_end_of_the_type_keeps_its_members() {
    let trailing = sorted_source(
        "class C\n{\n    private int _b;\n    public int A;\n#if X\n    public int X;\n#else\n    private int _y;\n#endif\n}\n",
    );
    assert_eq!(
        trailing,
        "class C\n{\n    public int A;\n#if X\n    public int X;\n#else\n    private int _y;\n#endif\n\n    private int _b;\n}\n"
    );
    let whole = "class C\n{\n#if X\n    private int _b;\n    public int A;\n#else\n    public int Z;\n#endif\n}\n";
    assert_eq!(sorted_source(whole), whole, "one block holds every member");
    let unclosed = "class C\n{\n    #region Open\n    private int _b;\n    public int A;\n}\n";
    assert_eq!(
        sorted_source(unclosed),
        unclosed,
        "an unclosed region holds them all"
    );
}

/// A conditional that opens inside a member ends the member where it closes: both of
/// its tails, and whatever else the later branches declare, travel with it.
#[test]
fn a_conditional_that_opens_inside_a_member_travels_with_it() {
    let tails = "    private string Zed() =>
#if A
        \"a\";
#elif B
        \"b\";
#else
        \"c\";
    private int _later;
#endif";
    let body = "    public bool Yes
    {
#if A
        get => true;
#else
        get => false;
#endif
    }";
    let source = format!("class C\n{{\n{tails}\n\n{body}\n\n    public int Alpha;\n}}\n");
    let sorted = sorted_source(&source);
    assert_eq!(
        sorted,
        format!("class C\n{{\n    public int Alpha;\n\n{body}\n\n{tails}\n}}\n")
    );
    assert_eq!(
        sorted_source(&sorted),
        sorted,
        "sorting twice changes nothing"
    );
}

/// The members of an enum keep their commas around a conditional.
#[test]
fn an_enum_with_a_conditional_keeps_every_member_and_comma() {
    let sorted = sorted_source("enum E\n{\n    C,\n#if X\n    B,\n#endif\n    A,\n    D\n}\n");
    assert_eq!(
        sorted,
        "enum E\n{\n#if X\n    B,\n#endif\n    A,\n    C,\n    D\n}\n"
    );
}
