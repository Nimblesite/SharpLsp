//! Which test labels are Muro's. Tests [VERIFY-UI-TEST-EXPLORER].

use super::*;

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
