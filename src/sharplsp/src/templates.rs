//! Generic `#line`-mapped template `AdditionalFiles` (e.g. NetWasm.UI `.nwui`).
//!
//! Configured extensions route to the C# sidecar for C# intelligence (hover,
//! completion, definition, references, rename, diagnostics) without depending
//! on the Razor compiler or a tree-sitter grammar (#619). Implements [RAZOR-TEMPLATES].

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::signal::Signal;

/// Configuration for generic `#line`-mapped template files in `sharplsp.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TemplatesConfig {
    /// File extensions (e.g. `[".nwui"]`) routed to the C# sidecar's `#line` projection path.
    pub extensions: Vec<String>,
}

/// The file types read as templates, as normalized keys. [SHARPLSP-ARCHITECTURE-STATE]
#[derive(Debug, Default)]
pub(crate) struct Templates(Signal<HashSet<String>>);

impl Templates {
    /// Replace the configured template file extensions.
    pub(crate) fn configure(&self, extensions: &[String]) {
        let normalized = extensions
            .iter()
            .filter_map(|extension| normalize_extension(extension))
            .collect();
        let _previous = self.0.set(normalized);
    }

    /// Whether an uppercase extension key (from `paths::extension_key`) is a configured template.
    pub(crate) fn holds(&self, key: &str) -> bool {
        self.0.read(|held| held.contains(key))
    }
}

/// Normalize one extension entry (`".nwui"`, `"nwui"`, `" .NWUI "`) to its uppercase key (`"NWUI"`).
fn normalize_extension(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SharpLspConfig;
    use crate::tree_sitter_parse::{LangId, TsParsers};
    use lsp_types::Uri;

    #[test]
    fn templates_config_parses_and_routes_configured_extensions() {
        let toml_str = "[templates]\nextensions = [\".nwui\", \"tmpl\"]\n";
        let config: SharpLspConfig = toml::from_str(toml_str).expect("valid templates toml");
        assert_eq!(config.templates.extensions, vec![".nwui", "tmpl"]);

        let templates = Templates::default();
        templates.configure(&config.templates.extensions);
        let nwui: Uri = "file:///repo/Counter.nwui".parse().expect("valid uri");
        let tmpl: Uri = "file:///repo/Page.TMPL".parse().expect("valid uri");
        let md: Uri = "file:///repo/README.md".parse().expect("valid uri");

        assert_eq!(LangId::from_uri(&nwui, &templates), Some(LangId::Template));
        assert_eq!(LangId::from_uri(&tmpl, &templates), Some(LangId::Template));
        assert_eq!(LangId::from_uri(&md, &templates), None);
        assert!(!LangId::Template.has_grammar());
        assert!(
            TsParsers::new()
                .parse(LangId::Template, "<p>{x}</p>")
                .is_err()
        );

        assert_eq!(
            LangId::from_uri(&nwui, &Templates::default()),
            None,
            "another root's templates are its own"
        );
        templates.configure(&[]);
        assert_eq!(LangId::from_uri(&nwui, &templates), None);
    }
}
