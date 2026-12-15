//! Every branch of a conditional is code to the outline, folding and the debugger.

use lsp_types::DocumentSymbol;

use super::super::{LangId, TsParsers};

fn parse(source: &str) -> tree_sitter::Tree {
    TsParsers::new().parse(LangId::CSharp, source).unwrap()
}

/// Every symbol of `source` at any depth, as `name@line`.
fn outline(source: &str) -> Vec<String> {
    fn walk(symbols: &[DocumentSymbol], found: &mut Vec<String>) {
        for symbol in symbols {
            found.push(format!("{}@{}", symbol.name, symbol.range.start.line));
            walk(symbol.children.as_deref().unwrap_or_default(), found);
        }
    }
    let mut found = Vec::new();
    walk(
        &crate::syntax::document_symbols(&parse(source), source),
        &mut found,
    );
    found
}

/// The multi-targeting shape: the branch the project builds is as often the
/// `#else` as the `#if`, so both are in the outline, at their own lines, and fold.
#[test]
fn every_branch_of_a_conditional_is_in_the_outline_and_folds() {
    let source = "class C
{
#if NET48
    void Old()
    {
    }
#elif NET8_0
    void Mid()
    {
    }
#else
    void New()
    {
#if TRACE
        void InnerA() { }
#else
        void InnerB() { }
#endif
    }
#endif
    void After() { }
}
";
    let expected = ["C@0", "Old@3", "Mid@7", "New@11", "After@20"];
    for source in [source.to_owned(), source.replace('\n', "\r\n")] {
        let tree = parse(&source);
        assert!(!tree.root_node().has_error(), "{}", tree.root_node());
        assert_eq!(outline(&source), expected);
        let nested = tree.root_node().to_sexp();
        assert_eq!(nested.matches("(local_function_statement").count(), 2);
        let folds: Vec<_> = crate::folding::folding_ranges(&tree, &source)
            .into_iter()
            .map(|range| (range.start_line, range.end_line))
            .collect();
        for fold in [(0, 21), (3, 5), (7, 9), (11, 18)] {
            assert!(folds.contains(&fold), "{fold:?} is not in {folds:?}");
        }
    }
}

/// Whole types and file-scoped namespaces branch too, however deep.
#[test]
fn a_type_declared_in_a_later_branch_is_in_the_outline() {
    let source = "namespace N;
#if A
#if B
class AB { }
#else
class A { }
#endif
#else
#if B
class B { int _b; }
#else
class None { int _n; }
#endif
#endif
class Always { }
";
    assert_eq!(
        outline(source),
        [
            "N@0",
            "AB@3",
            "A@5",
            "B@9",
            "_b@9",
            "None@11",
            "_n@11",
            "Always@14"
        ]
    );
}

/// Branches that each open the same declaration are no one program: the branches
/// together do not parse, so the first one alone is read and the rest of the file
/// keeps its outline.
#[test]
fn branches_that_split_a_declaration_fall_back_to_the_first() {
    let source = "#if A
class C : X {
#else
class C : Y {
#endif
    void M() { }
}
class D { void N() { } }
";
    let tree = parse(source);
    assert!(!tree.root_node().has_error(), "{}", tree.root_node());
    assert_eq!(outline(source), ["C@1", "M@5", "D@7", "N@7"]);
}

/// Half-typed conditionals never cost the rest of the file its outline.
#[test]
fn an_unfinished_conditional_still_answers() {
    for (source, expected) in [
        (
            "class C { }\n#if A\nclass D { }\n#else\nclass E { }\n",
            vec!["C@0", "D@2", "E@4"],
        ),
        ("class C { }\n#else\n", vec!["C@0"]),
        ("#if A\n#else\n#endif\nclass C { }\n", vec!["C@3"]),
        ("#if A\n#else", vec![]),
        ("#endif\nclass C { }", vec!["C@1"]),
    ] {
        assert_eq!(outline(source), expected, "{source}");
    }
}

/// One conditional whose branches do not go together costs only its own later branch.
#[test]
fn a_conditional_that_splits_a_declaration_costs_the_others_nothing() {
    let source = "class C
{
    string Split() =>
#if A
        \"a\";
#else
        \"b\";
#endif
#if A
    void Old() { }
#else
    void New() { }
#endif
    void After() { }
}
";
    let tree = parse(source);
    assert!(!tree.root_node().has_error(), "{}", tree.root_node());
    assert_eq!(
        outline(source),
        ["C@0", "Split@2", "Old@9", "New@11", "After@13"]
    );
}
