//! Which promises an Osprey file makes, from the JSON of `osprey 0.51.2`.
//! Tests [VERIFY-ADAPTERS-OSPREY].

use super::*;

/// The discipline of `text` in a project whose sources are `types` by default.
fn named(text: &str, types: Option<&str>) -> Option<String> {
    split(text, types).1.discipline
}

/// The shipped function is the one `VerifierVerdicts.agreed_is_what_ran` is proved about.
/// Tests [VERIFY-PROOFS].
#[test]
fn a_checker_is_named_when_it_is_proved_to_have_run() -> anyhow::Result<()> {
    let rows = crate::verifiers::proved("agreed", 9)?;
    for row in rows {
        let (current, exact) = (row["current"].as_str(), row["exact"].as_str());
        anyhow::ensure!(row["agreed"].as_str() == agreed(current, exact), "{row}");
    }
    Ok(())
}

/// Osprey 0.51.2 reads every one of these; earlier versions read only the exact spellings.
#[test]
fn a_header_counts_when_every_osprey_version_reads_it_the_same_way() {
    for (text, expected) in [
        ("// osprey: types=bounded\nnamespace a", "bounded"),
        ("//osprey: types=bounded", "bounded"),
        ("\n// note\n  // osprey: types=dependent  \n", "dependent"),
        ("namespace a\n// osprey: types=bounded", "bounded"),
        ("# osprey: types=bounded", "bounded"),
        ("// osprey: types=bounded extra", "bounded extra"),
    ] {
        for types in [None, Some("project"), Some("hm")] {
            assert_eq!(named(text, types).as_deref(), Some(expected), "{text:?}");
        }
    }
    for comment in [
        "/// osprey: types=bounded",
        "// osprey: flavor=ml types=bounded",
        "// Osprey: types=bounded",
        "// types=bounded",
        "// osprey: types bounded",
        "",
    ] {
        assert_eq!(named(comment, None), None, "{comment:?}");
        assert_eq!(named(comment, Some("bounded")).as_deref(), Some("bounded"));
    }
}

/// `osprey 0.51.2` accepts `scale (500, total)` against `@bound p in 0..100` in a `bounded`
/// project when the file starts with `// osprey:types=hm`: that header turned the checker
/// off, so nothing there may be called proved.
#[test]
fn a_header_only_some_versions_read_names_no_checker() {
    for header in [
        "// osprey:types=",
        "//osprey:types=",
        "//  osprey: types=",
        "// osprey: types =",
        "// osprey:\ttypes = ",
        "#osprey:types=",
        "\u{feff}// osprey: types=",
    ] {
        for (name, types, expected) in [
            ("hm", Some("bounded"), None),
            ("", Some("bounded"), None),
            ("bounded", None, None),
            ("bounded", Some("hm"), None),
            ("bounded", Some("bounded"), Some("bounded")),
        ] {
            let text = format!("{header}{name}\nmodule A\n");
            assert_eq!(
                named(&text, types).as_deref(),
                expected,
                "{text:?} {types:?}"
            );
        }
    }
    let first = "// osprey:types=hm\n// osprey: types=bounded\n";
    assert_eq!(
        named(first, Some("bounded")),
        None,
        "0.51.2 reads the first"
    );
    let theorem = "// osprey:types=dependent\n    theorem t : p := q\n";
    let (rest, source) = split(theorem, None);
    assert_eq!(rest, "// osprey:types=dependent\n\n", "0.51.2 parses it");
    assert_eq!((source.promises.len(), source.discipline), (1, None));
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

/// `--ast-json` of functions, effects and comments as the compiler prints them: a module
/// wraps each of its items with its visibility.
const TREE: &str = r#"{"program":{"doc":null,"statements":[
  {"kind":"Namespace","name":{"kind":"Identifier","_0":"n"},"file_scoped":true,"position":{"line":3,"column":0},"body":[
    {"kind":"Module","path":{"segments":["M"]},"position":{"line":4,"column":0},"body":[
      {"visibility":{"kind":"Exported"},"opaque":false,"declaration":{"kind":"Function","name":"pure","effects":[],"effect_tail":null,"effect_row_present":true,"body":{"kind":"Block","statements":[]},"position":{"line":6,"column":3}}},
      {"visibility":{"kind":"Exported"},"opaque":false,"declaration":{"kind":"Function","name":"inferred","effects":[],"effect_tail":null,"effect_row_present":false,"body":{"kind":"Integer","_0":1},"position":{"line":9,"column":3}}},
      {"visibility":{"kind":"Exported"},"opaque":false,"declaration":{"kind":"Function","name":"open","effects":[],"effect_tail":"e","effect_row_present":true,"body":null,"position":{"line":11,"column":3}}},
      {"visibility":{"kind":"Exported"},"opaque":false,"declaration":{"kind":"Function","name":"prints","effects":[{"name":"Out"}],"effect_tail":null,"effect_row_present":true,"position":{"line":12,"column":3}}},
      {"visibility":{"kind":"Private"},"opaque":false,"declaration":{"kind":"Effect","name":"Till","operations":[
        {"name":"take","mode":{"kind":"Value"},"position":{"line":16,"column":8}},
        {"name":"refuse","mode":{"kind":"Control"},"position":{"line":18,"column":8}}],"position":{"line":14,"column":4}}}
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

/// Each comment above `scale`, against `osprey 0.51.2` with a call that breaks the promise:
/// it refuses the first three and accepts the rest without a word.
#[test]
fn what_only_looks_like_a_promise_is_shown_as_one_nothing_checks() -> anyhow::Result<()> {
    let misspelt = |word| Some(Ignored::Misspelt(word));
    for (comment, expected) in [
        ("// @bound p in 0..100", None),
        ("//@bound p in 0..100", None),
        ("//\\t@bound  p  in  0 .. 100", None),
        ("/// @bound p in 0..100", Some(Ignored::Comment)),
        ("//// @bound p in 0..100", Some(Ignored::Comment)),
        ("// / @bound p in 0..100", Some(Ignored::Comment)),
        ("(* @bound p in 0..100 *)", Some(Ignored::Comment)),
        ("(** @bound p in 0..100 *)", Some(Ignored::Comment)),
        ("// @bounds p in 0..100", misspelt("@bound")),
        ("// @Bound p in 0..100", misspelt("@bound")),
        ("// @bonud p in 0..100", misspelt("@bound")),
        ("// @require p in 0..100", misspelt("@requires")),
        ("/// @ensure result in 0..100", misspelt("@ensures")),
    ] {
        let found = read(&above_scale(comment))?;
        let judged: Vec<_> = found
            .iter()
            .map(|row| (row.name.as_str(), row.ignored))
            .collect();
        anyhow::ensure!(judged == [("scale", expected)], "{comment}: {judged:?}");
        anyhow::ensure!(
            found
                .iter()
                .all(|row| row.text.starts_with('@') && !row.text.ends_with(')'))
        );
    }
    for other in [
        "// @law scale 0 = 0",
        "// @demands p",
        "// about @bound",
        "/// @param p the percentage",
        "/// @returns a share",
        "// plain",
        "//",
        "",
    ] {
        anyhow::ensure!(read(&above_scale(other))?.is_empty(), "{other}");
    }
    Ok(())
}

/// The tree of one function below `comment`.
fn above_scale(comment: &str) -> String {
    format!(
        r#"{{"program":{{"statements":[{{"kind":"Function","name":"scale","position":{{"line":2}}}}]}},"comments":[{{"line":1,"text":"{comment}"}}]}}"#
    )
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
