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
    handle(&params, &TsParsers::new(), &Host::new(None))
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
