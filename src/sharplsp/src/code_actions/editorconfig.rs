//! Lossless `.editorconfig` CST parser and writer. Implements [FIXALL-ENFORCE].
//!
//! Comments, blank lines, ordering, and unrelated keys survive every edit.

use std::path::{Path, PathBuf};

/// One physical line of an `.editorconfig` file, kept losslessly.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    /// Blank or whitespace-only line.
    Blank(String),
    /// Comment or unrecognized line preserved verbatim.
    Comment(String),
    /// Section header line (`[pattern]`).
    Section {
        /// Original line text.
        raw: String,
        /// Trimmed section pattern inside brackets.
        header: String,
    },
    /// Key-value assignment (`key = value`).
    Entry {
        /// Original line text.
        raw: String,
        /// Trimmed key name.
        key: String,
        /// Trimmed value text.
        value: String,
    },
}

impl Line {
    /// Return the verbatim source text of this line.
    fn as_str(&self) -> &str {
        match self {
            Self::Blank(raw)
            | Self::Comment(raw)
            | Self::Section { raw, .. }
            | Self::Entry { raw, .. } => raw,
        }
    }
}

/// Lossless `.editorconfig` syntax tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorConfigDoc {
    /// Ordered lines of the document.
    lines: Vec<Line>,
    /// Whether the original text ended with a trailing newline.
    trailing_newline: bool,
    /// Whether the original text began with a UTF-8 BOM.
    bom: bool,
    /// The line ending the original text used: CRLF or LF.
    newline: &'static str,
}

impl EditorConfigDoc {
    /// Parse an `.editorconfig` document without losing comments or whitespace.
    pub fn parse(text: &str) -> Self {
        let body = text.strip_prefix('\u{FEFF}');
        let bom = body.is_some();
        let body = body.unwrap_or(text);
        Self {
            lines: body.lines().map(parse_line).collect(),
            trailing_newline: body.ends_with('\n'),
            bom,
            newline: if body.contains("\r\n") { "\r\n" } else { "\n" },
        }
    }

    /// Render back to source text. Unmodified documents round-trip byte-for-byte.
    pub fn render(&self) -> String {
        let lines = self.lines.iter().map(Line::as_str).collect::<Vec<_>>();
        let mut out = String::from(if self.bom { "\u{FEFF}" } else { "" });
        out.push_str(&lines.join(self.newline));
        if self.trailing_newline && !lines.is_empty() {
            out.push_str(self.newline);
        }
        out
    }

    /// Whether the preamble (before any `[section]`) declares `root = true`.
    pub fn is_root(&self) -> bool {
        self.lines
            .iter()
            .take_while(|line| !matches!(line, Line::Section { .. }))
            .any(|line| {
                matches!(
                    line,
                    Line::Entry { key, value, .. }
                        if key.eq_ignore_ascii_case("root") && value.eq_ignore_ascii_case("true")
                )
            })
    }

    /// Ensure `root = true` is present in the preamble.
    pub fn ensure_root(&mut self) {
        if self.is_root() {
            return;
        }
        self.lines.insert(
            0,
            Line::Entry {
                raw: "root = true".to_string(),
                key: "root".to_string(),
                value: "true".to_string(),
            },
        );
        self.trailing_newline = true;
    }

    /// Set `key = value` inside `[section]`, updating in place or inserting at the
    /// end of the section (creating `[section]` if missing). Returns `true` if changed.
    pub fn set_key(&mut self, section: &str, key: &str, value: &str) -> bool {
        if let Some((start, end)) = self.section_range(section) {
            return self.upsert_in_range(start, end, key, value);
        }
        self.append_section(section, key, value);
        true
    }

    /// Whether any section in this document declares one of `keys`.
    pub fn defines_any(&self, keys: &[&str]) -> bool {
        self.lines.iter().any(|line| {
            matches!(
                line,
                Line::Entry { key, .. } if keys.iter().any(|wanted| key.eq_ignore_ascii_case(wanted))
            )
        })
    }

    /// Return `(first_body_idx, exclusive_end_idx)` for the last `[section]`,
    /// the one that takes effect, if present.
    fn section_range(&self, target: &str) -> Option<(usize, usize)> {
        let header_idx = self
            .lines
            .iter()
            .rposition(|line| matches!(line, Line::Section { header, .. } if header == target))?;
        let body_start = header_idx + 1;
        let body_end = self
            .lines
            .get(body_start..)
            .and_then(|rest| {
                rest.iter()
                    .position(|line| matches!(line, Line::Section { .. }))
            })
            .map_or(self.lines.len(), |offset| body_start + offset);
        Some((body_start, body_end))
    }

    /// Update the last `key` inside `start..end` (the one that takes effect)
    /// or insert it before trailing blanks.
    fn upsert_in_range(&mut self, start: usize, end: usize, key: &str, value: &str) -> bool {
        let rendered = format!("{key} = {value}");
        if let Some(slice) = self.lines.get_mut(start..end) {
            for line in slice.iter_mut().rev() {
                if let Line::Entry {
                    raw,
                    key: existing_key,
                    value: existing_val,
                } = line
                {
                    if existing_key.eq_ignore_ascii_case(key) {
                        if existing_val == value {
                            return false;
                        }
                        *raw = rendered;
                        *existing_val = value.to_string();
                        return true;
                    }
                }
            }
        }
        let insert_at = self.last_non_blank(start, end);
        self.lines.insert(
            insert_at,
            Line::Entry {
                raw: rendered,
                key: key.to_string(),
                value: value.to_string(),
            },
        );
        self.trailing_newline = true;
        true
    }

    /// Index immediately after the last non-blank line in `start..end`.
    fn last_non_blank(&self, start: usize, end: usize) -> usize {
        (start..end)
            .rev()
            .find(|&idx| {
                self.lines
                    .get(idx)
                    .is_some_and(|line| !matches!(line, Line::Blank(_)))
            })
            .map_or(start, |idx| idx + 1)
    }

    /// Append a new `[section]` containing `key = value`.
    fn append_section(&mut self, section: &str, key: &str, value: &str) {
        if !self.lines.is_empty() && !matches!(self.lines.last(), Some(Line::Blank(_))) {
            self.lines.push(Line::Blank(String::new()));
        }
        self.lines.push(Line::Section {
            raw: format!("[{section}]"),
            header: section.to_string(),
        });
        self.lines.push(Line::Entry {
            raw: format!("{key} = {value}"),
            key: key.to_string(),
            value: value.to_string(),
        });
        self.trailing_newline = true;
    }
}

/// Parse one physical line into its CST variant.
fn parse_line(raw: &str) -> Line {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Line::Blank(raw.to_string());
    }
    if trimmed.starts_with('#') || trimmed.starts_with(';') {
        return Line::Comment(raw.to_string());
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Line::Section {
            raw: raw.to_string(),
            header: inner.trim().to_string(),
        };
    }
    if let Some((key, value)) = trimmed.split_once('=') {
        return Line::Entry {
            raw: raw.to_string(),
            key: key.trim().to_string(),
            value: value.trim().to_string(),
        };
    }
    Line::Comment(raw.to_string())
}

/// Resolve the target `.editorconfig`: nearest ancestor with `root = true`,
/// or `<solution_dir>/.editorconfig` if none exists. [FIXALL-ENFORCE]
pub fn resolve_target(solution_dir: &Path) -> PathBuf {
    let mut cursor = Some(solution_dir);
    while let Some(dir) = cursor {
        let candidate = dir.join(".editorconfig");
        if std::fs::read_to_string(&candidate)
            .is_ok_and(|content| EditorConfigDoc::parse(&content).is_root())
        {
            return candidate;
        }
        cursor = dir.parent();
    }
    solution_dir.join(".editorconfig")
}

/// Find nested `.editorconfig` files under `solution_dir` that override any of `keys`.
/// [FIXALL-ENFORCE]
pub fn find_overriding_files(solution_dir: &Path, keys: &[&str]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    crate::source_walk::collect_files(solution_dir, is_editorconfig, &mut files);
    let own = solution_dir.join(".editorconfig");
    let mut found: Vec<PathBuf> = files
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| *path != own)
        .filter(|path| {
            std::fs::read_to_string(path)
                .is_ok_and(|text| EditorConfigDoc::parse(&text).defines_any(keys))
        })
        .collect();
    found.sort();
    found
}

/// Whether `path` names an `.editorconfig` file.
fn is_editorconfig(path: &Path) -> bool {
    crate::paths::file_name_of(path) == Some(".editorconfig")
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code — panics are the correct failure mode"
)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_comments_blank_lines_and_ordering() {
        let original = "# top comment\nroot = true\n\n[*.cs]\n# keep var\ncsharp_style_var_elsewhere = false\nindent_size = 4\n";
        let mut doc = EditorConfigDoc::parse(original);
        assert_eq!(doc.render(), original);

        assert!(doc.set_key("*.cs", "csharp_style_var_elsewhere", "true:error"));
        assert!(doc.set_key("*.cs", "dotnet_diagnostic.IDE0007.severity", "error"));
        assert!(!doc.set_key("*.cs", "dotnet_diagnostic.IDE0007.severity", "error"));

        let rendered = doc.render();
        assert!(rendered.contains("# top comment\n"));
        assert!(rendered.contains("# keep var\n"));
        assert!(rendered.contains("csharp_style_var_elsewhere = true:error\n"));
        assert!(rendered.contains("indent_size = 4\n"));
        assert!(rendered.contains("dotnet_diagnostic.IDE0007.severity = error\n"));
    }

    /// A Visual Studio file starts with a BOM and ends lines with CRLF: the
    /// BOM never hides `root = true`, and an edit keeps both byte-for-byte
    /// (#640, #641).
    #[test]
    fn bom_and_crlf_survive_and_never_hide_root() {
        let original = "\u{FEFF}root = true\r\n\r\n[*.cs]\r\nindent_size = 4\r\n";
        let mut doc = EditorConfigDoc::parse(original);
        assert!(doc.is_root(), "the BOM never hides root = true");
        assert_eq!(doc.render(), original, "an untouched file round-trips");
        assert!(doc.set_key("*.cs", "dotnet_diagnostic.IDE0007.severity", "error"));
        let rendered = doc.render();
        assert!(
            rendered.starts_with("\u{FEFF}root = true\r\n"),
            "{rendered:?}"
        );
        assert!(
            rendered.contains("indent_size = 4\r\ndotnet_diagnostic.IDE0007.severity = error\r\n"),
            "the new key uses the file's CRLF: {rendered:?}"
        );
        assert!(
            !rendered.replace("\r\n", "").contains('\n'),
            "no bare LF: {rendered:?}"
        );
    }

    /// `.editorconfig` is last-wins: with a section or key repeated, the edit
    /// lands on the one that takes effect, so the rule is really enforced (#642).
    #[test]
    fn a_repeated_section_or_key_is_set_where_it_takes_effect() {
        let key = "dotnet_diagnostic.IDE0007.severity";
        let mut doc = EditorConfigDoc::parse(
            "[*.cs]\nIDE_KEY = none\n\n[*.cs]\nIDE_KEY = none\nIDE_KEY = warning\n"
                .replace("IDE_KEY", key)
                .as_str(),
        );
        assert!(doc.set_key("*.cs", key, "error"));
        let rendered = doc.render();
        let values: Vec<&str> = rendered
            .lines()
            .filter_map(|line| line.strip_prefix(&format!("{key} = ")))
            .collect();
        assert_eq!(
            values.last(),
            Some(&"error"),
            "the effective value: {rendered}"
        );
        assert_eq!(values.len(), 3, "no key is added or lost: {rendered}");
        assert!(
            !doc.set_key("*.cs", key, "error"),
            "setting it again changes nothing"
        );

        let mut first_only = EditorConfigDoc::parse("[*.cs]\nindent_size = 4\n\n[*.cs]\n");
        assert!(first_only.set_key("*.cs", key, "error"));
        assert!(
            first_only
                .render()
                .ends_with(&format!("[*.cs]\n{key} = error\n")),
            "a missing key goes into the last section: {}",
            first_only.render()
        );
    }

    #[test]
    fn creates_fsharp_section_and_root_when_absent() {
        let mut doc = EditorConfigDoc::parse("");
        doc.ensure_root();
        assert!(doc.set_key(
            "*.{fs,fsi,fsx}",
            "dotnet_diagnostic.SLSPF0102.severity",
            "error",
        ));
        assert_eq!(
            doc.render(),
            "root = true\n\n[*.{fs,fsi,fsx}]\ndotnet_diagnostic.SLSPF0102.severity = error\n"
        );
    }

    #[test]
    fn detects_overriding_nested_editorconfig() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            nested.join(".editorconfig"),
            "[*.cs]\ndotnet_diagnostic.IDE0007.severity = none\n",
        )
        .unwrap();
        let found = find_overriding_files(tmp.path(), &["dotnet_diagnostic.IDE0007.severity"]);
        assert_eq!(found, vec![nested.join(".editorconfig")]);
    }

    /// A link back to an ancestor is walked once: the override is found once
    /// and the scan ends instead of overflowing the stack (#639).
    #[cfg(unix)]
    #[test]
    fn a_link_cycle_under_the_solution_is_scanned_once() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            nested.join(".editorconfig"),
            "[*.cs]\ndotnet_diagnostic.IDE0007.severity = none\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join(".editorconfig"), "root = true\n").unwrap();
        std::os::unix::fs::symlink(tmp.path(), nested.join("loop")).unwrap();
        let found = find_overriding_files(tmp.path(), &["dotnet_diagnostic.IDE0007.severity"]);
        assert_eq!(found.len(), 1, "one override, found once: {found:?}");
        assert!(
            found
                .first()
                .is_some_and(|path| path.ends_with("sub/.editorconfig")),
            "{found:?}"
        );
        assert!(
            find_overriding_files(tmp.path(), &["indent_size"]).is_empty(),
            "a key no nested file sets has no override"
        );
    }
}
