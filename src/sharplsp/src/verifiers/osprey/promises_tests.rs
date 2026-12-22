//! Which promises an Osprey file makes, from the JSON of `osprey 0.51.1`.
//! Tests [VERIFY-ADAPTERS-OSPREY].

use super::*;

/// Every answer here is `osprey 0.51.1`'s: a header it ignores is no header.
#[test]
fn a_header_is_what_the_compiler_reads_as_one() {
    for (text, expected) in [
        ("// osprey: types=bounded\nnamespace a", Some("bounded")),
        ("//osprey: types=bounded", Some("bounded")),
        (
            "\n// note\n  // osprey: types=dependent  \n",
            Some("dependent"),
        ),
        ("namespace a\n// osprey: types=bounded", Some("bounded")),
        ("# osprey: types=bounded", Some("bounded")),
        ("// osprey: types=bounded extra", Some("bounded extra")),
        ("/// osprey: types=bounded", None),
        ("// osprey:types=bounded", None),
        ("// osprey: flavor=ml types=bounded", None),
        ("// Osprey: types=bounded", None),
        ("//  osprey: types=bounded", None),
        ("\u{feff}// osprey: types=bounded", None),
        ("// types=bounded", None),
        ("", None),
    ] {
        assert_eq!(discipline(text), expected, "{text:?}");
        let (_, source) = split(text, None);
        assert_eq!(source.discipline.as_deref(), expected, "{text:?}");
        let (_, source) = split(text, Some("project"));
        assert_eq!(
            source.discipline.as_deref(),
            expected.or(Some("project")),
            "{text:?}"
        );
    }
}

#[test]
fn theorems_and_citations_are_taken_out_line_for_line() {
    let text = "// osprey: types=dependent\nmodule A\n    theorem two (n : Nat) : n = n := rfl\n    export f x = x\n";
    let (rest, source) = split(text, None);
    assert_eq!(
        rest,
        "// osprey: types=dependent\nmodule A\n\n    export f x = x\n"
    );
    let names: Vec<_> = source
        .promises
        .iter()
        .map(|found| (found.name.as_str(), found.line, found.needs))
        .collect();
    assert_eq!(names, [("two", 2, Some("dependent"))]);

    let cited = "// osprey: types=leanexport\nmodule T\n    uses lean Nat.add_comm from a.ndjson\n";
    let (_, source) = split(cited, None);
    let names: Vec<_> = source
        .promises
        .iter()
        .map(|found| found.name.as_str())
        .collect();
    assert_eq!(names, ["Nat.add_comm"]);

    for untouched in [
        "module A\n    theorem t : p\n",
        "// osprey: types=bounded\n    uses lean X from y\n",
    ] {
        let (rest, source) = split(untouched, None);
        assert_eq!((rest.as_str(), source.promises.len()), (untouched, 0));
    }
}

/// `source_graph` JSON of functions, effects and comments as the compiler prints them.
const TREE: &str = r#"{"program":{"doc":null,"statements":[
  {"kind":"Namespace","name":{"kind":"Identifier","_0":"n"},"file_scoped":true,"position":{"line":3,"column":0},"body":[
    {"kind":"Module","path":{"segments":["M"]},"position":{"line":4,"column":0},"body":[
      {"kind":"Function","name":"pure","effects":[],"effect_tail":null,"effect_row_present":true,"body":{"kind":"Block","statements":[]},"position":{"line":6,"column":3}},
      {"kind":"Function","name":"inferred","effects":[],"effect_tail":null,"effect_row_present":false,"body":{"kind":"Integer","_0":1},"position":{"line":9,"column":3}},
      {"kind":"Function","name":"open","effects":[],"effect_tail":"e","effect_row_present":true,"body":null,"position":{"line":11,"column":3}},
      {"kind":"Function","name":"prints","effects":[{"name":"Out"}],"effect_tail":null,"effect_row_present":true,"position":{"line":12,"column":3}},
      {"kind":"Effect","name":"Till","operations":[
        {"name":"take","mode":{"kind":"Value"},"position":{"line":16,"column":8}},
        {"name":"refuse","mode":{"kind":"Control"},"position":{"line":18,"column":8}}],"position":{"line":14,"column":4}}
    ]}]}]},
  "comments":[
    {"line":5,"column":4,"text":"// @bound p in 0..100"},
    {"line":8,"column":4,"text":"//   @ensures result in 0..10"},
    {"line":15,"column":8,"text":"// @requires amount in 0..5"},
    {"line":17,"column":8,"text":"// @ensures result in 0..5"},
    {"line":19,"column":0,"text":"// @bound nothing below"},
    {"line":2,"column":0,"text":"// about @bound"}]}"#;

#[test]
fn promises_belong_to_the_next_declaration() -> anyhow::Result<()> {
    let mut found: Vec<_> = read(TREE)?
        .into_iter()
        .map(|found| (found.line, found.name, found.kind, found.ignored))
        .collect();
    found.sort_by_key(|row| row.0);
    let expected = [
        (4, "pure", Kind::Argument, None),
        (5, "pure", Kind::Effects, None),
        (7, "inferred", Kind::Answer, None),
        (14, "take", Kind::Argument, None),
        (16, "refuse", Kind::Answer, Some(Ignored::Control)),
        (
            18,
            "@bound nothing below",
            Kind::Argument,
            Some(Ignored::Homeless),
        ),
    ]
    .map(|(line, name, kind, ignored)| (line, name.to_owned(), kind, ignored));
    anyhow::ensure!(found == expected, "{found:?}");
    Ok(())
}

#[test]
fn output_that_is_not_a_tree_is_an_error_and_depth_is_not() -> anyhow::Result<()> {
    for broken in [
        "",
        "{}",
        "null",
        r#"{"program":{}}"#,
        r#"{"program":{"statements":[]}}"#,
    ] {
        anyhow::ensure!(read(broken).is_err(), "accepted {broken:?}");
    }
    let deep = format!("{}1{}", "{\"left\":".repeat(5000), "}".repeat(5000));
    let tree = format!(
        r#"{{"program":{{"statements":[{{"kind":"Function","name":"f","effect_row_present":true,"body":{deep},"position":{{"line":1}}}}]}},"comments":[]}}"#
    );
    anyhow::ensure!(
        read(&tree)?.len() == 1,
        "a long expression is skipped, not walked"
    );
    Ok(())
}
