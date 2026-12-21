//! Go to Proof Definition over real Muro-generated F# and C# test files.
//! Implements [VERIFY-UI-TEST-EXPLORER], [VERIFY-TESTING].
#![expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]

use std::path::Path;

use super::*;
use crate::host_state::Host;
use crate::paths::native_path_to_uri;

/// What `muro emit rounding.muro --backend fsharp-test` writes (manual/fsharp-test.md).
const FSHARP_TESTS: &str = "module roundingTests\nopen Xunit\n\nlet MURO_BOOK = \"...\"\n\n\
// rounding.muro:9 round-ok\n[<Fact(DisplayName = \"rounding.muro:9 round-ok\")>]\nlet round_ok () =\n    \
Assert.Equal(1, 1)\n\n// rounding.muro:42 keep-eq\n\
[<Fact(DisplayName = \"rounding.muro:42 keep-eq\", Skip = \"keep-eq (rounding.muro:42): argument 1 normal form is a stream\")>]\n\
let keep_eq () =\n    ()\n\n[<Fact>]\nlet hand_written () =\n    Assert.True(true)\n";

/// What `muro emit proofs/rounding.muro --backend csharp-test` writes (manual/csharp-test.md).
const CSHARP_TESTS: &str = "public class roundingTests\n{\n    \
[Xunit.Fact(DisplayName = \"proofs/rounding.muro:9 round-ok\")]\n    public void round_ok()\n    {\n    }\n\n    \
[Xunit.Fact(DisplayName = \"adds two numbers\")]\n    public void adds()\n    {\n    }\n}\n";

fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(path.parent().ok_or_else(|| anyhow::anyhow!("no parent"))?)?;
    std::fs::write(path, text)?;
    Ok(())
}

fn origin(test_file: &Path, line: u32) -> anyhow::Result<Option<ProofOrigin>> {
    let params = ProofOriginParams {
        uri: native_path_to_uri(test_file)?,
        line,
    };
    handle(&params, &TsParsers::new(), &Host::default())
}

/// F# first: an F# fact two folders below the project root finds the book at the root,
/// from its attribute line or its name line, and a skipped fact still navigates.
#[test]
fn fsharp_fact_goes_to_its_muro_equation() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let book = dir.path().join("Ledger/rounding.muro");
    let tests = dir.path().join("Ledger/Tests/Generated/roundingTests.fs");
    write(
        &book,
        "def round-ok : evidence {1 \u{2261} 1 : Nat} := refl\n",
    )?;
    write(&tests, FSHARP_TESTS)?;
    let expected = |line: u32, definition: &str| -> anyhow::Result<Option<ProofOrigin>> {
        Ok(Some(ProofOrigin {
            uri: native_path_to_uri(&book)?,
            line,
            definition: definition.to_owned(),
        }))
    };
    assert_eq!(
        origin(&tests, 6)?,
        expected(8, "round-ok")?,
        "from the attribute line"
    );
    assert_eq!(
        origin(&tests, 7)?,
        expected(8, "round-ok")?,
        "from the declared name"
    );
    assert_eq!(
        origin(&tests, 8)?,
        expected(8, "round-ok")?,
        "from the body"
    );
    assert_eq!(
        origin(&tests, 13)?,
        expected(41, "keep-eq")?,
        "a skipped fact still has its equation"
    );
    assert_eq!(
        origin(&tests, 16)?,
        None,
        "a hand-written fact has no Muro origin"
    );
    assert_eq!(origin(&tests, 0)?, None, "the module header is no test");
    Ok(())
}

/// C#: the label's subfolder resolves, and a `DisplayName` that is not a Muro label is ignored.
#[test]
fn csharp_fact_goes_to_its_muro_equation() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let book = dir.path().join("Ledger/proofs/rounding.muro");
    let tests = dir.path().join("Ledger/Ledger.Tests/roundingTests.cs");
    write(
        &book,
        "def round-ok : evidence {1 \u{2261} 1 : Nat} := refl\n",
    )?;
    write(&tests, CSHARP_TESTS)?;
    let found = origin(&tests, 3)?;
    assert_eq!(found.as_ref().map(|o| o.line), Some(8));
    assert_eq!(
        found.as_ref().map(|o| o.definition.as_str()),
        Some("round-ok")
    );
    assert_eq!(found.map(|o| o.uri), Some(native_path_to_uri(&book)?));
    assert_eq!(
        origin(&tests, 2)?.map(|o| o.line),
        Some(8),
        "from the attribute line"
    );
    assert_eq!(
        origin(&tests, 8)?,
        None,
        "a plain DisplayName is no Muro label"
    );
    Ok(())
}

/// A label whose book is gone navigates nowhere rather than to a guess.
#[test]
fn missing_book_has_no_origin() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let tests = dir.path().join("Ledger/roundingTests.fs");
    write(&tests, FSHARP_TESTS)?;
    assert_eq!(origin(&tests, 7)?, None);
    write(
        &dir.path().join("Ledger/other.muro"),
        "def x : run Nat := 0\n",
    )?;
    assert_eq!(origin(&tests, 7)?, None, "another book is not this one");
    write(
        &dir.path().join("rounding.muro"),
        "def round-ok : run Nat := 0\n",
    )?;
    assert_eq!(
        origin(&tests, 7)?.map(|o| o.line),
        Some(8),
        "found above the project too"
    );
    Ok(())
}

/// A label is a path below the test's folders: an absolute path or a `..` climb that
/// names a real book elsewhere on disk navigates nowhere, while a subfolder still does.
#[test]
fn labels_never_escape_the_test_folders() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let outside = dir.path().join("elsewhere/secret.muro");
    write(&outside, "def leak : run Nat := 0\n")?;
    let absolute = outside.to_string_lossy().replace('\\', "/");
    let tests = dir.path().join("Ledger/Tests/escapeTests.cs");
    let fact = |label: &str| {
        format!(
            "public class T\n{{\n    [Xunit.Fact(DisplayName = \"{label}:1 leak\")]\n    public void t() {{ }}\n}}\n"
        )
    };
    write(&tests, &fact(&absolute))?;
    assert_eq!(origin(&tests, 2)?, None, "an absolute label is refused");
    write(&tests, &fact("../../elsewhere/secret.muro"))?;
    assert_eq!(origin(&tests, 2)?, None, "a parent climb is refused");
    write(&tests, &fact("elsewhere/secret.muro"))?;
    assert_eq!(
        origin(&tests, 2)?.map(|o| o.uri),
        Some(native_path_to_uri(&outside)?),
        "a plain subfolder label found from an ancestor still resolves"
    );
    Ok(())
}

/// Every malformed label is rejected; spaces in the book's path survive.
#[test]
fn labels_parse_strictly() {
    let label = |file, line, definition| {
        Some(MuroLabel {
            file,
            line,
            definition,
        })
    };
    assert_eq!(
        parse_label("rounding.muro:9 round-ok"),
        label("rounding.muro", 9, "round-ok")
    );
    assert_eq!(
        parse_label("my proofs/r.muro:12 a"),
        label("my proofs/r.muro", 12, "a")
    );
    for bad in [
        "rounding.muro:0 round-ok",
        "rounding.muro:9",
        "rounding.muro:9 ",
        "rounding.muro:x round-ok",
        "rounding.muro:-1 round-ok",
        "rounding.muro:9 two words",
        "rounding.lean:9 round-ok",
        ".muro:9 a",
        "adds two numbers",
        "",
    ] {
        assert_eq!(parse_label(bad), None, "{bad:?}");
    }
}

/// Real `leantesting.json` + `laws-manifest.json` fixture matching `wieslawsoltes/LeanTesting`.
const LEANTESTING_JSON: &str = r#"{
  "leanDirectory": "lean",
  "lawsManifest": "lean/generated/laws-manifest.json"
}"#;

const LAWS_MANIFEST_JSON: &str = r#"{
  "suite": "LeanTestingExample",
  "laws": [
    {
      "theorem": "LeanTestingExample.Clamp.clamp_within",
      "leanFile": "lean/LeanTestingExample/Clamp.lean"
    },
    {
      "theorem": "LeanTestingExample.Clamp.clamp_idempotent",
      "leanFile": "lean/LeanTestingExample/Clamp.lean"
    }
  ]
}"#;

const LEAN_CLAMP_FILE: &str = "\
namespace LeanTestingExample.Clamp

def clamp (lo hi x : Int) : Int :=
  if x < lo then lo else if x > hi then hi else x

theorem clamp_within (lo hi x : Int) (h : lo <= hi) :
    lo <= clamp lo hi x ∧ clamp lo hi x <= hi := by
  sorry

lemma clamp_idempotent (lo hi x : Int) :
    clamp lo hi (clamp lo hi x) = clamp lo hi x := by
  sorry
";

/// A `LeanTesting` project: `leantesting.json`, its laws manifest, the Clamp Lean
/// file and the test file `test_name` holding `test_source`.
fn leantesting_project(
    root: &Path,
    test_name: &str,
    test_source: &str,
) -> anyhow::Result<(std::path::PathBuf, std::path::PathBuf)> {
    let lean_file = root.join("lean/LeanTestingExample/Clamp.lean");
    let tests = root.join("tests").join(test_name);
    write(&root.join("leantesting.json"), LEANTESTING_JSON)?;
    write(
        &root.join("lean/generated/laws-manifest.json"),
        LAWS_MANIFEST_JSON,
    )?;
    write(&lean_file, LEAN_CLAMP_FILE)?;
    write(&tests, test_source)?;
    Ok((lean_file, tests))
}

/// The origin of the Clamp law `name`, declared on zero-based `line`.
fn clamp_law(lean_file: &Path, line: u32, name: &str) -> anyhow::Result<Option<ProofOrigin>> {
    Ok(Some(ProofOrigin {
        uri: native_path_to_uri(lean_file)?,
        line,
        definition: format!("LeanTestingExample.Clamp.{name}"),
    }))
}

/// F# first: `[<Theory; LeanVectors("clamp"); VerifiesLaw("...")>]` jumps directly to the
/// Lean theorem line via `leantesting.json` -> `laws-manifest.json`.
#[test]
fn fsharp_leantesting_verifies_law_goes_to_lean_theorem() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (lean_file, tests) = leantesting_project(
        dir.path(),
        "ClampConformance.fs",
        "module ClampConformance\nopen Xunit\n\n\
         [<Theory; LeanVectors(\"clamp\"); VerifiesLaw(\"LeanTestingExample.Clamp.clamp_within\")>]\n\
         let clamp_matches_model (v: obj) =\n    Assert.NotNull(v)\n\n\
         [<Fact; VerifiesLaw(LeanLaws.Clamp.clamp_idempotent)>]\n\
         let clamp_idemp () =\n    Assert.True(true)\n\n\
         [<Fact; VerifiesLaw(\"LeanTestingExample.Clamp.missing_law\")>]\n\
         let missing_law_test () =\n    Assert.True(true)\n",
    )?;

    let found = origin(&tests, 4)?;
    assert_eq!(found, clamp_law(&lean_file, 5, "clamp_within")?);
    let via_catalog = origin(&tests, 8)?;
    assert_eq!(via_catalog, clamp_law(&lean_file, 9, "clamp_idempotent")?);
    assert_eq!(origin(&tests, 12)?, None, "unknown law navigates nowhere");
    Ok(())
}

/// C#: `[Theory, LeanVectors("clamp"), VerifiesLaw("...")]` and `[LeanLaw(LeanLaws...)]`
/// both resolve to the exact Lean theorem line.
#[test]
fn csharp_leantesting_verifies_law_and_lean_law_go_to_lean_theorem() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (lean_file, tests) = leantesting_project(
        dir.path(),
        "ClampConformance.cs",
        "public class ClampConformance\n{\n\
             [Theory, LeanVectors(\"clamp\"), VerifiesLaw(\"LeanTestingExample.Clamp.clamp_within\")]\n\
             public void Clamp_matches_the_model(object v) { }\n\n\
             [LeanLaw(LeanLaws.LeanTestingExample.Clamp.clamp_idempotent)]\n\
             public static int Clamp(int lo, int hi, int x) => x;\n\
         }\n",
    )?;

    assert_eq!(
        origin(&tests, 3)?,
        clamp_law(&lean_file, 5, "clamp_within")?
    );
    assert_eq!(
        origin(&tests, 6)?,
        clamp_law(&lean_file, 9, "clamp_idempotent")?
    );
    Ok(())
}

/// Two namespaces with the same short law: a catalog name that fits both is ambiguous
/// and navigates nowhere, while the fully qualified name still finds its own theorem.
#[test]
fn ambiguous_catalog_law_names_never_guess() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let alpha = dir.path().join("lean/Alpha.lean");
    let beta = dir.path().join("lean/Beta.lean");
    let tests = dir.path().join("tests/Laws.fs");
    write(&dir.path().join("leantesting.json"), "{}")?;
    write(
        &dir.path().join("laws-manifest.json"),
        r#"{"laws":[
            {"theorem":"Alpha.Clamp.clamp_ok","leanFile":"lean/Alpha.lean"},
            {"theorem":"Beta.Clamp.clamp_ok","leanFile":"lean/Beta.lean"}]}"#,
    )?;
    write(
        &alpha,
        "namespace Alpha.Clamp\ntheorem clamp_ok : True := trivial\nend Alpha.Clamp\n",
    )?;
    write(
        &beta,
        "namespace Beta.Clamp\n\ntheorem clamp_ok : True := trivial\nend Beta.Clamp\n",
    )?;
    write(
        &tests,
        "module Laws\nopen Xunit\n\n\
         [<Fact; VerifiesLaw(LeanLaws.Clamp.clamp_ok)>]\n\
         let ambiguous () = ()\n\n\
         [<Fact; VerifiesLaw(\"Beta.Clamp.clamp_ok\")>]\n\
         let exact () = ()\n",
    )?;
    assert_eq!(origin(&tests, 4)?, None, "two laws end in .Clamp.clamp_ok");
    assert_eq!(
        origin(&tests, 7)?,
        Some(ProofOrigin {
            uri: native_path_to_uri(&beta)?,
            line: 2,
            definition: "Beta.Clamp.clamp_ok".to_owned(),
        })
    );
    Ok(())
}

/// Manifest and leanFile paths cannot escape the `leantesting.json` root via `..` or absolute
/// paths, and theorem line scanning ignores comments/strings while matching qualified names.
#[test]
fn leantesting_confines_paths_and_ignores_comments() -> anyhow::Result<()> {
    let outer = tempfile::tempdir()?;
    let secret = outer.path().join("outside.lean");
    write(&secret, "theorem leaked : True := trivial\n")?;
    let root = outer.path().join("repo");
    let lean = root.join("lean/Clamp.lean");
    let tests = root.join("tests/ClampTests.fs");
    write(
        &root.join("leantesting.json"),
        r#"{"lawsManifest":"laws-manifest.json"}"#,
    )?;
    write(
        &root.join("laws-manifest.json"),
        &format!(
            r#"{{"laws":[
                {{"theorem":"App.leaked","leanFile":"../outside.lean"}},
                {{"theorem":"App.abs","leanFile":"{}"}},
                {{"theorem":"App.Clamp.ok","leanFile":"lean/Clamp.lean"}}
            ]}}"#,
            secret.to_string_lossy().replace('\\', "/")
        ),
    )?;
    write(
        &lean,
        "-- theorem ok is only a comment\n\
         /- block comment\n\
         theorem ok : True := trivial\n\
         -/\n\
         def note := \"theorem ok\"\n\
         theorem Clamp.ok : True := trivial\n",
    )?;
    write(
        &tests,
        "module ClampTests\nopen Xunit\n\n\
         [<Fact; VerifiesLaw(\"App.leaked\")>]\nlet a () = ()\n\n\
         [<Fact; VerifiesLaw(\"App.abs\")>]\nlet b () = ()\n\n\
         [<Fact; VerifiesLaw(\"App.Clamp.ok\")>]\nlet c () = ()\n",
    )?;
    assert_eq!(origin(&tests, 4)?, None, ".. escape refused");
    assert_eq!(origin(&tests, 7)?, None, "absolute escape refused");
    assert_eq!(
        origin(&tests, 10)?,
        Some(ProofOrigin {
            uri: native_path_to_uri(&lean)?,
            line: 5,
            definition: "App.Clamp.ok".to_owned(),
        }),
        "skips line/block comments and strings, matches qualified theorem Clamp.ok"
    );
    Ok(())
}
