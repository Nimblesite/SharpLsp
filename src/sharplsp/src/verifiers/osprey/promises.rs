//! The promises one Osprey file makes. Implements [VERIFY-ADAPTERS-OSPREY].

use std::fmt;

use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// The discipline that reads `@bound`, `@requires` and `@ensures`.
const BOUNDED: &str = "bounded";

/// The disciplines whose modules hold statements Osprey's own syntax tree cannot, each
/// with the word that starts one.
const FACTS: [(&str, &str); 2] = [("dependent", "theorem "), ("leanexport", "uses lean ")];

/// What a promise is about, which decides which refusals break it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `![]`: the function finishes and has no side effects.
    Effects,
    /// `@bound` or `@requires`: every caller passes a value in range.
    Argument,
    /// `@ensures`: every answer is in range.
    Answer,
    /// A theorem, or a Lean proof the module cites.
    Theorem,
}

/// Why Osprey's word on a promise is not enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignored {
    /// It is about what a control operation answers, some of which Osprey's check misses
    /// ([osprey#851](https://github.com/Nimblesite/osprey/issues/851)).
    Control,
    /// No declaration stands below it.
    Homeless,
    /// It is in a kind of comment Osprey reads no promise from.
    Comment,
    /// Its first word is almost, but not, this one.
    Misspelt(&'static str),
}

/// One promise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promise {
    /// The declaration that makes it.
    pub name: String,
    /// Zero-based line it is written on.
    pub line: i64,
    /// The promise as written, or what it means where it is only punctuation.
    pub text: String,
    /// What it is about.
    pub kind: Kind,
    /// The discipline that must run for it to be checked; `None` when Osprey always does.
    pub needs: Option<&'static str>,
    /// Why nothing Osprey says proves it, whatever runs.
    pub ignored: Option<Ignored>,
}

impl Promise {
    /// Whether it bounds one named parameter of a function.
    pub fn is_bound(&self) -> bool {
        self.text.starts_with("@bound")
    }
}

/// A file's discipline and its promises, in source order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    /// The discipline its header names.
    pub discipline: Option<String>,
    /// Every promise.
    pub promises: Vec<Promise>,
}

impl Source {
    /// This source with the promises its syntax tree holds.
    pub fn with(mut self, found: Vec<Promise>) -> Self {
        self.promises.extend(found);
        self.promises.sort_by_key(|promise| promise.line);
        self
    }

    /// Whether the checker that reads `promise` is the one this file names.
    pub fn names_checker_of(&self, promise: &Promise) -> bool {
        promise
            .needs
            .is_none_or(|needs| self.discipline.as_deref() == Some(needs))
    }
}

/// Take the statements only a discipline can parse out of `text`. Returns the rest, line
/// for line, for Osprey's parser, and what was taken: the tree cannot hold them, so this
/// follows the disciplines' own rule, one statement per line, by its first word. A file
/// without a header has the discipline its project gives every source, if any.
pub fn split(text: &str, project_types: Option<&str>) -> (String, Source) {
    let current = current_header(text).or(project_types);
    let discipline = agreed(current, exact_header(text).or(project_types)).map(str::to_owned);
    let fact = FACTS.into_iter().find(|(name, _)| current == Some(*name));
    let mut source = Source {
        discipline,
        promises: Vec::new(),
    };
    let Some((needs, word)) = fact else {
        return (text.to_owned(), source);
    };
    let mut rest = String::with_capacity(text.len());
    for (line, content) in text.lines().enumerate() {
        if let Some(stated) = content.trim_start().strip_prefix(word) {
            source
                .promises
                .push(fact_promise(line, content.trim(), stated, needs));
        } else {
            rest.push_str(content);
        }
        rest.push('\n');
    }
    (rest, source)
}

/// The promise a `theorem` or `uses lean` statement makes.
fn fact_promise(line: usize, text: &str, stated: &str, needs: &'static str) -> Promise {
    let ends = |ch: char| ch.is_whitespace() || matches!(ch, '(' | ':' | '{' | '[');
    Promise {
        name: stated.split(ends).next().unwrap_or(stated).to_owned(),
        line: crate::verifiers::count(line),
        text: text.to_owned(),
        kind: Kind::Theorem,
        needs: Some(needs),
        ignored: None,
    }
}

/// The spellings of the header every Osprey version reads.
const HEADERS: [&str; 4] = [
    "// osprey: types=",
    "//osprey: types=",
    "# osprey: types=",
    "#osprey: types=",
];

/// The discipline versions before 0.51.2 read: the first line that starts with exactly one
/// of [`HEADERS`], the rest of it being the name.
fn exact_header(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find_map(|line| {
        let mut spellings = HEADERS.iter();
        spellings.find_map(|header| line.strip_prefix(header).map(str::trim))
    })
}

/// The discipline 0.51.2 and later read (`discipline_marker`): spacing and a leading
/// byte-order mark do not matter.
fn current_header(text: &str) -> Option<&str> {
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim);
    lines.find_map(|line| {
        let comment = line.strip_prefix("//").or_else(|| line.strip_prefix('#'))?;
        let directive = comment.trim_start().strip_prefix("osprey:")?;
        let value = directive.trim_start().strip_prefix("types")?;
        value.trim_start().strip_prefix('=').map(str::trim)
    })
}

/// The discipline both readings name, none when they differ: taking either one's word would
/// show a promise as kept that the installed version did not check. Mirrors
/// `VerifierVerdicts.agreed` in `src/proofs`.
fn agreed<'a>(current: Option<&'a str>, exact: Option<&str>) -> Option<&'a str> {
    current.filter(|name| exact == Some(*name))
}

/// The promises in `osprey <file> --ast-json`.
pub fn read(json: &str) -> serde_json::Result<Vec<Promise>> {
    let document: Document = serde_json::from_str(json)?;
    let mut declared = Vec::new();
    let mut promises = Vec::new();
    collect(document.program.statements, &mut declared, &mut promises);
    declared.sort_by_key(|found| found.line);
    promises.extend(
        document
            .comments
            .iter()
            .filter_map(|note| contract(note, &declared)),
    );
    Ok(promises)
}

/// A function or an effect's operation, which the contracts above it describe.
struct Declared {
    /// Its name.
    name: String,
    /// One-based line.
    line: i64,
    /// A control operation: a handler answers it with `resume`, if at all.
    control: bool,
}

/// Collect the declarations of `nodes` and the `![]` promises among them.
fn collect(nodes: Vec<Node>, declared: &mut Vec<Declared>, promises: &mut Vec<Promise>) {
    for node in nodes {
        for operation in node.operations {
            declared.push(Declared {
                name: operation.name,
                line: operation.position.line,
                control: operation.mode.kind == "Control",
            });
        }
        if let (true, Name(Some(name))) = (node.kind == "Function", node.name) {
            if node.effect_row_present && node.effects.is_empty() && node.effect_tail.is_none() {
                promises.push(pure_promise(&name, node.position.line));
            }
            declared.push(Declared {
                name,
                line: node.position.line,
                control: false,
            });
        }
        collect(node.body.0, declared, promises);
        collect(
            node.declaration.map(|item| *item).into_iter().collect(),
            declared,
            promises,
        );
    }
}

/// What `![]` on the function `name` promises.
fn pure_promise(name: &str, line: i64) -> Promise {
    Promise {
        name: name.to_owned(),
        line: crate::verifiers::zero_based(line),
        text: "Always finishes and has no side effects.".to_owned(),
        kind: Kind::Effects,
        needs: None,
        ignored: None,
    }
}

/// The words that make a comment a promise, and what each promises.
const CONTRACTS: [(&str, Kind); 3] = [
    ("@bound", Kind::Argument),
    ("@requires", Kind::Argument),
    ("@ensures", Kind::Answer),
];

/// The promise in the comment `note`, made by the next declaration below it. One that
/// Osprey skips, for its spelling, its kind of comment or its place, is still a promise its
/// author relies on, so it is kept and never checked.
fn contract(note: &Comment, declared: &[Declared]) -> Option<Promise> {
    let marks = |ch: char| ch.is_whitespace() || matches!(ch, '/' | '#' | '(' | '*' | ')');
    let text = note.text.trim_start_matches(marks);
    let text = text.strip_suffix("*)").unwrap_or(text).trim_end();
    let word = text.split_whitespace().next()?;
    let (meant, kind) = closest(word)?;
    let owner = declared.iter().find(|found| found.line > note.line);
    let control = owner.is_some_and(|found| found.control) && kind == Kind::Answer;
    let ignored = if word != meant {
        Some(Ignored::Misspelt(meant))
    } else if !in_plain_comment(&note.text) {
        Some(Ignored::Comment)
    } else if owner.is_none() {
        Some(Ignored::Homeless)
    } else {
        control.then_some(Ignored::Control)
    };
    Some(Promise {
        name: owner.map_or(text, |found| &found.name).to_owned(),
        line: crate::verifiers::zero_based(note.line),
        text: text.to_owned(),
        kind,
        needs: Some(BOUNDED),
        ignored,
    })
}

/// Osprey drops one `//` and reads what is left: a third slash is part of the text
/// ([osprey#849](https://github.com/Nimblesite/osprey/issues/849)).
fn in_plain_comment(text: &str) -> bool {
    let rest = text.strip_prefix("//").map(str::trim_start);
    rest.is_some_and(|rest| rest.starts_with('@'))
}

/// The contract `word` is, or was meant to be: at most two letters away, in any case.
fn closest(word: &str) -> Option<(&'static str, Kind)> {
    let word = word.strip_prefix('@')?.to_lowercase();
    CONTRACTS
        .into_iter()
        .map(|(name, kind)| (distance(&word, name.trim_start_matches('@')), name, kind))
        .filter(|(apart, ..)| *apart <= 2)
        .min_by_key(|(apart, ..)| *apart)
        .map(|(_, name, kind)| (name, kind))
}

/// How many letters must be added, dropped or replaced to turn `left` into `right`.
fn distance(left: &str, right: &str) -> usize {
    let first: Vec<usize> = (0..=right.chars().count()).collect();
    let last = left.chars().fold(first, |above, letter| {
        let mut row = vec![above.first().map_or(0, |start| start + 1)];
        for (other, pair) in right.chars().zip(above.windows(2)) {
            let &[diagonal, up] = pair else { continue };
            let left = row.last().copied().unwrap_or_default();
            let replaced = diagonal + usize::from(letter != other);
            row.push(replaced.min(up + 1).min(left + 1));
        }
        row
    });
    last.last().copied().unwrap_or_default()
}

/// `--ast-json`.
#[derive(Deserialize)]
struct Document {
    /// The program.
    program: Program,
    /// Every comment.
    comments: Vec<Comment>,
}

/// The program.
#[derive(Deserialize)]
struct Program {
    /// Top-level statements.
    statements: Vec<Node>,
}

/// A comment, its text with its markers.
#[derive(Deserialize)]
struct Comment {
    /// One-based line.
    line: i64,
    /// Text.
    text: String,
}

/// A statement; only functions, effects and the scopes around them matter here.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Node {
    /// Statement kind.
    kind: String,
    /// Its name, when it is plain text.
    name: Name,
    /// Declared effects.
    effects: Vec<IgnoredAny>,
    /// The variable of an open effect row.
    effect_tail: Option<IgnoredAny>,
    /// The author wrote an effect row.
    effect_row_present: bool,
    /// An effect's operations.
    operations: Vec<Operation>,
    /// Statements inside a scope.
    body: Scope,
    /// The statement a module item wraps with its visibility.
    declaration: Option<Box<Node>>,
    /// Where it is.
    position: Position,
}

/// One operation of an effect.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Operation {
    /// Its name.
    name: String,
    /// How a handler answers it.
    mode: Mode,
    /// Where it is.
    position: Position,
}

/// How a handler answers an operation.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Mode {
    /// `Value` or `Control`.
    kind: String,
}

/// A one-based line; zero where the compiler records none.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Position {
    /// One-based line.
    line: i64,
}

/// A name that is a string; the structured names of scopes are skipped.
#[derive(Default)]
struct Name(Option<String>);

/// The statements of a scope; a function's body, an expression, is skipped unread so
/// its depth costs nothing.
#[derive(Default)]
struct Scope(Vec<Node>);

/// Reads the plain form of a value whose other form is an object, and skips the object.
struct Plain;

impl<'de> Visitor<'de> for Plain {
    type Value = Name;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a name")
    }

    fn visit_str<E>(self, text: &str) -> Result<Name, E> {
        Ok(Name(Some(text.to_owned())))
    }

    fn visit_unit<E>(self) -> Result<Name, E> {
        Ok(Name(None))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Name, A::Error> {
        skip(map).map(|()| Name(None))
    }
}

/// Reads a list of statements and skips an expression.
struct Statements;

impl<'de> Visitor<'de> for Statements {
    type Value = Scope;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("statements or an expression")
    }

    fn visit_unit<E>(self) -> Result<Scope, E> {
        Ok(Scope::default())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Scope, A::Error> {
        let mut nodes = Vec::new();
        while let Some(node) = seq.next_element()? {
            nodes.push(node);
        }
        Ok(Scope(nodes))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Scope, A::Error> {
        skip(map).map(|()| Scope::default())
    }
}

/// Read past an object.
fn skip<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
    Ok(())
}

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(Plain)
    }
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(Statements)
    }
}

#[cfg(test)]
#[path = "promises_tests.rs"]
mod tests;
