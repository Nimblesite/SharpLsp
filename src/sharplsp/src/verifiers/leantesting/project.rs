//! A `LeanTesting` project as its files describe it: `leantesting.json`, the laws
//! manifest, the method inventory and the source contracts. The formats belong to
//! <https://github.com/wieslawsoltes/LeanTesting>. Implements [VERIFY-ADAPTERS-LEANTESTING].

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::paths;

/// The settings file that marks a project.
pub const SETTINGS_FILE: &str = "leantesting.json";

/// Cap reads of workspace-supplied files at 4 MiB so a hostile manifest cannot OOM the host.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// The settings a run reads, each path relative to the file's own directory and
/// defaulting as the tool defaults it.
#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// The Lake project that holds the proofs.
    pub lean_directory: String,
    /// Every registered law.
    pub laws_manifest: String,
    /// The methods, and the hash of each source, when the laws were last reviewed.
    pub inventory: String,
    /// Patterns that pin the source text a law models.
    pub contracts: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lean_directory: "formal".to_owned(),
            laws_manifest: "formal/build/laws-manifest.json".to_owned(),
            inventory: "formal/method_inventory.json".to_owned(),
            contracts: "formal/contracts.json".to_owned(),
        }
    }
}

/// `laws-manifest.json`.
#[derive(Debug, Default, Deserialize)]
struct Laws {
    /// Registered laws.
    #[serde(default)]
    laws: Vec<Law>,
}

/// One theorem and the .NET code it speaks about.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Law {
    /// Fully qualified theorem name.
    pub theorem: String,
    /// The module that declares it; empty in manifests that only serve navigation.
    pub lean_module: String,
    /// The `.lean` file, relative to the project root.
    pub lean_file: String,
    /// The .NET source it models, or empty when it models none.
    pub source_file: String,
    /// The modelled lines, as `L7-L21`.
    pub source_lines: String,
    /// The author's one-line description.
    pub summary: String,
}

/// `contracts.json`.
#[derive(Debug, Default, Deserialize)]
struct Contracts {
    /// Declared contracts.
    #[serde(default)]
    contracts: Vec<Contract>,
}

/// A pattern the modelled source must still contain.
#[derive(Debug, Clone, Deserialize)]
pub struct Contract {
    /// Dotted ID the tool reports violations under.
    pub id: String,
    /// The source it reads, relative to the project root.
    pub file: String,
    /// The theorem that relies on it.
    pub law: String,
}

/// `method_inventory.json`.
#[derive(Debug, Default, Deserialize)]
struct Inventory {
    /// Reviewed sources by project-relative path.
    #[serde(default)]
    files: BTreeMap<String, InventoryFile>,
}

/// One reviewed source.
#[derive(Debug, Default, Deserialize)]
struct InventoryFile {
    /// Its methods in source order.
    #[serde(default)]
    methods: Vec<Method>,
}

/// A method and its one-based line span.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Method {
    /// Type-qualified name.
    pub name: String,
    /// First line.
    pub start: i64,
    /// Last line.
    pub end: i64,
}

/// Everything one run needs.
#[derive(Debug)]
pub struct Project {
    /// The directory every path is relative to.
    pub root: PathBuf,
    /// The Lake project.
    pub lean_directory: PathBuf,
    /// Registered laws.
    pub laws: Vec<Law>,
    /// Source contracts.
    pub contracts: Vec<Contract>,
    /// Reviewed methods by project-relative source path.
    pub inventory: BTreeMap<String, Vec<Method>>,
    /// The sources have been reviewed at least once: the inventory exists.
    pub reviewed: bool,
}

impl Project {
    /// Read the project `settings_file` marks. The contracts and the inventory may not
    /// exist yet; the laws manifest must.
    pub fn load(settings_file: &Path, text: &str) -> Result<Self> {
        let root = paths::directory_of(settings_file).context("the settings file has no folder")?;
        let settings: Settings = serde_json::from_str(&strict_json(text))
            .with_context(|| format!("{} is not valid", settings_file.display()))?;
        let inventory: Inventory = read_optional(&root, &settings.inventory)?;
        let contracts: Contracts = read_optional(&root, &settings.contracts)?;
        Ok(Self {
            reviewed: paths::resolve_against(&settings.inventory, Some(&root)).is_file(),
            lean_directory: paths::resolve_against(&settings.lean_directory, Some(&root)),
            laws: read_laws(&paths::resolve_against(
                &settings.laws_manifest,
                Some(&root),
            ))?,
            contracts: contracts.contracts,
            inventory: inventory
                .files
                .into_iter()
                .map(|(path, file)| (path, file.methods))
                .collect(),
            root,
        })
    }

    /// The absolute path of a project-relative `file`.
    pub fn path(&self, file: &str) -> PathBuf {
        paths::resolve_against(file, Some(&self.root))
    }
}

/// The laws `manifest` registers.
pub fn read_laws(manifest: &Path) -> Result<Vec<Law>> {
    let laws: Laws = parse(manifest)?;
    Ok(laws.laws)
}

/// The settings in `file`.
pub fn read_settings(file: &Path) -> Result<Settings> {
    Ok(serde_json::from_str(&strict_json(&read_bounded(file)?))?)
}

/// `file` under `root`, or its empty form when it does not exist.
fn read_optional<T: DeserializeOwned + Default>(root: &Path, file: &str) -> Result<T> {
    let path = paths::resolve_against(file, Some(root));
    if path.is_file() {
        parse(&path)
    } else {
        Ok(T::default())
    }
}

/// Parse a JSON file, naming it on failure.
fn parse<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = read_bounded(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("{} is not valid", path.display()))
}

/// Read a UTF-8 file, refusing one over [`MAX_FILE_BYTES`].
fn read_bounded(path: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    let _ = std::fs::File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= MAX_FILE_BYTES,
        "the file exceeds {MAX_FILE_BYTES} bytes"
    );
    Ok(String::from_utf8(bytes)?)
}

/// `text` without the byte-order mark, comments and trailing commas the tool accepts in
/// its settings file and strict JSON does not; every other character keeps its line.
fn strict_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{feff}');
    while let Some(next) = rest.chars().next() {
        let (kept, after) = if next == '"' {
            rest.split_at(string_length(rest))
        } else if rest.starts_with("//") {
            ("", rest.split_at(rest.find('\n').unwrap_or(rest.len())).1)
        } else if rest.starts_with("/*") {
            ("", rest.split_once("*/").map_or("", |(_, after)| after))
        } else {
            rest.split_at(next.len_utf8())
        };
        if matches!(next, '}' | ']') {
            let trimmed = out.trim_end().trim_end_matches(',').len();
            out.truncate(trimmed);
        }
        out.push_str(kept);
        rest = after;
    }
    out
}

/// Bytes of the string literal `text` opens with, quotes included.
fn string_length(text: &str) -> usize {
    let mut escaped = false;
    text.char_indices()
        .skip(1)
        .find(|(_, ch)| {
            let closes = *ch == '"' && !escaped;
            escaped = *ch == '\\' && !escaped;
            closes
        })
        .map_or(text.len(), |(at, _)| at + 1)
}

/// Zero-based line of `theorem <name>` or `lemma <name>` in a `.lean` file, ignoring
/// comments. `None` when two namespaces declare that short name: no line beats a wrong one.
pub fn theorem_line(lean_file: &Path, theorem: &str) -> Option<u32> {
    let short_name = theorem.rsplit('.').next().unwrap_or(theorem);
    let content = read_bounded(lean_file).ok()?;
    let mut depth = 0usize;
    let mut declared = content
        .lines()
        .enumerate()
        .filter(|(_, line)| declares(&without_comments(line, &mut depth), theorem, short_name));
    match (declared.next(), declared.next()) {
        (Some((line, _)), None) => u32::try_from(line).ok(),
        _ => None,
    }
}

/// Strip Lean `--` line comments, nested `/- ... -/` block comments, and string literals.
fn without_comments(line: &str, block_depth: &mut usize) -> String {
    let mut chars = line.chars().peekable();
    let (mut in_str, mut out) = (false, String::with_capacity(line.len()));
    while let Some(ch) = chars.next() {
        if *block_depth > 0 {
            advance_block_comment(ch, &mut chars, block_depth);
        } else if in_str {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == '"' {
                in_str = false;
            }
        } else if ch == '-' && chars.peek() == Some(&'-') {
            break;
        } else if ch == '/' && chars.peek() == Some(&'-') {
            let _ = chars.next();
            *block_depth += 1;
        } else if ch == '"' {
            in_str = true;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Update nested `/- ... -/` block comment depth for one consumed character.
fn advance_block_comment(
    ch: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    depth: &mut usize,
) {
    if ch == '/' && chars.peek() == Some(&'-') {
        let _ = chars.next();
        *depth += 1;
    } else if ch == '-' && chars.peek() == Some(&'/') {
        let _ = chars.next();
        *depth = depth.saturating_sub(1);
    }
}

/// True when `line` declares `theorem <name>` or `lemma <name>` (short or qualified).
fn declares(line: &str, full_theorem: &str, short_name: &str) -> bool {
    let mut words = line.split_whitespace();
    while let Some(word) = words.next() {
        if word == "theorem" || word == "lemma" {
            let Some(raw) = words.next() else {
                return false;
            };
            let ident = raw.split([':', '(', '{', '[']).next().unwrap_or(raw);
            return ident == short_name
                || ident == full_theorem
                || full_theorem.ends_with(&format!(".{ident}"));
        }
    }
    false
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
