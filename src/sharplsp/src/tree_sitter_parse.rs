//! Tree-sitter integration for incremental parsing of C# and F#.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use lsp_types::Uri;
use tree_sitter::{Language, Parser, Tree};

use crate::host_state::Host;
use crate::templates::Templates;

mod branches;

/// Language identifier for routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LangId {
    /// C# (.cs files).
    CSharp,
    /// F# (.fs, .fsx, .fsi, .fsscript files).
    FSharp,
    /// Razor (.razor components, .cshtml pages and views). The C# sidecar owns
    /// it, and its Razor compiler is the only parser: there is no tree-sitter
    /// Razor grammar. Implements [RAZOR-ARCHITECTURE-ROUTING].
    Razor,
    /// Generic `#line`-mapped template `AdditionalFiles` (e.g. `.nwui`), routed
    /// to the C# sidecar without a tree-sitter grammar or Razor compiler (#619).
    Template,
}

impl LangId {
    /// Detect language from a file URI.
    ///
    /// Decodes the URI through the sanctioned converter first — sniffing the
    /// raw URI string breaks on query suffixes and percent-encoding, silently
    /// routing a document to the wrong sidecar. Falls back to the raw string
    /// for non-`file://` schemes (e.g. `untitled:`) so extension sniffing
    /// still works there. [GitHub #110]
    pub fn from_uri(uri: &Uri, templates: &Templates) -> Option<Self> {
        let raw = uri.as_str();
        let path = crate::paths::uri_to_path(raw).unwrap_or_else(|_| raw.to_string());
        Self::from_path(Path::new(&path), templates)
    }

    /// Detect language from a file path.
    pub fn from_path(path: &Path, templates: &Templates) -> Option<Self> {
        let ext = crate::paths::extension_key(path)?;
        match ext.as_str() {
            "CS" => Some(Self::CSharp),
            "FS" | "FSX" | "FSI" | "FSSCRIPT" => Some(Self::FSharp),
            "RAZOR" | "CSHTML" => Some(Self::Razor),
            other if templates.holds(other) => Some(Self::Template),
            _ => None,
        }
    }

    /// Whether the host parses this language with tree-sitter. Razor and generic
    /// templates have no grammar.
    pub const fn has_grammar(self) -> bool {
        !matches!(self, Self::Razor | Self::Template)
    }
}

/// Manages tree-sitter parsers and parse trees.
pub struct TsParsers {
    /// Compiled C# tree-sitter grammar.
    csharp_language: Language,
    /// Compiled F# tree-sitter grammar, for implementation and script files.
    fsharp_language: Language,
}

impl TsParsers {
    /// Create a new parser manager with both grammars loaded.
    pub fn new() -> Self {
        let csharp_language: Language = tree_sitter_c_sharp::LANGUAGE.into();
        let fsharp_language: Language = tree_sitter_fsharp::LANGUAGE_FSHARP.into();
        Self {
            csharp_language,
            fsharp_language,
        }
    }

    /// Parse source code for a given language, every branch of a C# conditional as
    /// code. [SHARPLSP-ARCHITECTURE-SYNTAX-BRANCHES]
    pub fn parse(&self, lang: LangId, source: &str) -> Result<Tree> {
        let mut parser = self.parser(lang)?;
        match lang {
            LangId::CSharp => branches::parse_all(&mut parser, source),
            _ => branches::parse_first(&mut parser, source),
        }
    }

    /// Parse source code with its directives as nodes: what an edit that moves code
    /// must see. Only the first branch of a C# conditional is code.
    pub fn parse_directives(&self, lang: LangId, source: &str) -> Result<Tree> {
        branches::parse_first(&mut self.parser(lang)?, source)
    }

    /// A parser for `lang`.
    fn parser(&self, lang: LangId) -> Result<Parser> {
        let language = match lang {
            LangId::CSharp => &self.csharp_language,
            LangId::FSharp => &self.fsharp_language,
            LangId::Razor | LangId::Template => {
                anyhow::bail!("Template language has no tree-sitter grammar")
            }
        };
        let mut parser = Parser::new();
        parser
            .set_language(language)
            .with_context(|| format!("failed to set {lang:?} language"))?;
        Ok(parser)
    }
}

/// Parse one file addressed by PATH, preferring its live buffer over disk.
///
/// Implements [SE-LIVE-BUFFER]. Every tree-sitter feature that addresses a file
/// by path — Solution Explorer symbols, member sorting, debugger stop
/// classification — needs the same three steps, and getting the live-buffer
/// half wrong analyses the last save instead of what the user is looking at.
/// Sharing it means that can only ever be wrong in one place.
pub fn parse_file(file_path: &str, parsers: &TsParsers, host: &Host) -> Result<(String, Tree)> {
    let (lang, source) = live_source(file_path, host)?;
    let tree = parsers.parse(lang, &source)?;
    Ok((source, tree))
}

/// [`parse_file`] with its directives as nodes ([`TsParsers::parse_directives`]).
pub fn parse_file_directives(
    file_path: &str,
    parsers: &TsParsers,
    host: &Host,
) -> Result<(String, Tree)> {
    let (lang, source) = live_source(file_path, host)?;
    let tree = parsers.parse_directives(lang, &source)?;
    Ok((source, tree))
}

/// The language and current text of the file at `file_path`.
fn live_source(file_path: &str, host: &Host) -> Result<(LangId, String)> {
    let source = host.vfs.read_live_or_disk(file_path)?;
    let lang = LangId::from_path(Path::new(file_path), &host.templates)
        .context("unsupported file type")?;
    Ok((lang, source))
}

/// Parsed syntax trees keyed by document URI. The key is the URI's string
/// form: `lsp_types::Uri` carries an interior-mutable cache, so a map keyed
/// by the struct trips `clippy::mutable_key_type`; lookups still take `&Uri`.
#[derive(Debug, Default)]
pub(crate) struct Trees(HashMap<String, Tree>);

impl Trees {
    /// Create an empty store.
    pub(crate) fn new() -> Self {
        Self(HashMap::new())
    }

    /// The cached tree for `uri`, if it has been parsed.
    pub(crate) fn get(&self, uri: &Uri) -> Option<&Tree> {
        self.0.get(uri.as_str())
    }

    /// Cache `tree` for `uri`, returning the tree it replaces.
    pub(crate) fn insert(&mut self, uri: &Uri, tree: Tree) -> Option<Tree> {
        self.0.insert(uri.as_str().to_owned(), tree)
    }

    /// Drop the cached tree for `uri`, returning it.
    pub(crate) fn remove(&mut self, uri: &Uri) -> Option<Tree> {
        self.0.remove(uri.as_str())
    }
}

impl FromIterator<(Uri, Tree)> for Trees {
    fn from_iter<I: IntoIterator<Item = (Uri, Tree)>>(iter: I) -> Self {
        Self(
            iter.into_iter()
                .map(|(uri, tree)| (uri.as_str().to_owned(), tree))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Language routing must sniff the extension from the decoded URI path,
    /// not the raw URI string — a query suffix or exotic encoding must not
    /// silently misroute a document to the wrong sidecar. [GitHub #110]
    #[test]
    fn from_uri_decodes_the_uri_before_sniffing_the_extension() {
        let fs_with_query: Uri = "file:///c:/dir/Library.fs?v=2".parse().expect("valid uri");
        assert_eq!(
            LangId::from_uri(&fs_with_query, &Templates::default()),
            Some(LangId::FSharp)
        );

        let encoded_cs: Uri = "file:///c%3A/dir/Program.cs".parse().expect("valid uri");
        assert_eq!(
            LangId::from_uri(&encoded_cs, &Templates::default()),
            Some(LangId::CSharp)
        );

        let unknown: Uri = "file:///c:/dir/readme.txt".parse().expect("valid uri");
        assert_eq!(LangId::from_uri(&unknown, &Templates::default()), None);
    }

    /// Razor components and Razor pages and views are one language, owned by the
    /// C# sidecar and never parsed by tree-sitter. [RAZOR-ARCHITECTURE-ROUTING]
    #[test]
    fn razor_and_cshtml_files_are_razor_without_a_grammar() {
        let component: Uri = "file:///c:/app/Pages/Counter.razor"
            .parse()
            .expect("valid uri");
        let view: Uri = "file:///c:/app/Views/Home/Index.CSHTML"
            .parse()
            .expect("valid uri");
        assert_eq!(
            LangId::from_uri(&component, &Templates::default()),
            Some(LangId::Razor)
        );
        assert_eq!(
            LangId::from_uri(&view, &Templates::default()),
            Some(LangId::Razor)
        );
        assert!(!LangId::Razor.has_grammar());
        assert!(LangId::CSharp.has_grammar() && LangId::FSharp.has_grammar());
        let parsed = TsParsers::new().parse(LangId::Razor, "<p>@x</p>");
        assert!(
            parsed.is_err(),
            "Razor must never reach a tree-sitter parser"
        );
    }
}
