//! Muro's generated tests. The engine ships Muro's own backend; this is what only a .NET
//! host can know. `--backend fsharp-test` and `--backend csharp-test` emit xUnit facts with
//! `DisplayName = "<file>.muro:<line> <def>"`
//! ([manual/fsharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/fsharp-test.md),
//! [manual/csharp-test.md](https://github.com/murolang/muro/blob/v0.28.23/manual/csharp-test.md)).
//! Implements [VERIFY-UI-TEST-EXPLORER].

use anyhow::Result;

use crate::paths::{find_upward, native_path_to_uri};
use crate::proof_origin::{ProofOrigin, TestDeclaration};

/// A parsed `"<file>.muro:<line> <def>"` label.
#[derive(Debug, PartialEq, Eq)]
struct MuroLabel<'a> {
    /// The book, relative to the directory Muro ran in.
    file: &'a str,
    /// One-based line of the equation.
    line: u32,
    /// The definition's name.
    definition: &'a str,
}

/// The equation a generated test's label names.
pub fn test_origin(test: &TestDeclaration<'_>) -> Result<Option<ProofOrigin>> {
    let label = test.label();
    let Some(muro) = label.as_deref().and_then(parse_label) else {
        return Ok(None);
    };
    let Some(book) = find_upward(&test.folder, muro.file) else {
        tracing::debug!("proof origin label names a book that does not exist");
        return Ok(None);
    };
    Ok(Some(ProofOrigin {
        uri: native_path_to_uri(&book)?,
        line: muro.line.saturating_sub(1),
        definition: muro.definition.to_owned(),
    }))
}

/// Split `"<file>.muro:<line> <def>"`; anything else is not a Muro label.
fn parse_label(label: &str) -> Option<MuroLabel<'_>> {
    const BOOK: &str = ".muro:";
    let split = label.find(BOOK)?;
    let file = label.get(..split + BOOK.len() - 1)?;
    let (line, definition) = label.get(split + BOOK.len()..)?.split_once(' ')?;
    let line = line.parse::<u32>().ok().filter(|line| *line > 0)?;
    let named = file.len() > BOOK.len() - 1;
    (named && !definition.is_empty() && !definition.contains(char::is_whitespace)).then_some(
        MuroLabel {
            file,
            line,
            definition,
        },
    )
}

#[cfg(test)]
#[path = "muro_tests.rs"]
mod tests;
