//! Generic `#line`-mapped template `AdditionalFiles` (e.g. NetWasm.UI `.nwui`).
//!
//! Configured extensions route to the C# sidecar for C# intelligence (hover,
//! completion, definition, references, rename, diagnostics) without depending
//! on the Razor compiler or a tree-sitter grammar (#619). Implements [RAZOR-TEMPLATES].

use std::collections::HashSet;
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// Configuration for generic `#line`-mapped template files in `sharplsp.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TemplatesConfig {
    /// File extensions (e.g. `[".nwui"]`) routed to the C# sidecar's `#line` projection path.
    pub extensions: Vec<String>,
}

/// Process-wide set of active normalized template extension keys.
static EXTENSIONS: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();

/// Access the process-wide template extension set.
fn store() -> &'static RwLock<HashSet<String>> {
    EXTENSIONS.get_or_init(|| RwLock::new(HashSet::new()))
}

/// Normalize one extension entry (`".nwui"`, `"nwui"`, `" .NWUI "`) to its uppercase key (`"NWUI"`).
fn normalize_extension(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_ascii_uppercase())
}

/// Replace the active set of configured template file extensions.
pub fn configure(extensions: &[String]) {
    let normalized: HashSet<String> = extensions
        .iter()
        .filter_map(|ext| normalize_extension(ext))
        .collect();
    let mut guard = store()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = normalized;
}

/// Whether an uppercase extension key (from `paths::extension_key`) is a configured template.
pub fn is_template_extension(ext_key: &str) -> bool {
    store()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(ext_key)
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

        configure(&config.templates.extensions);
        let nwui: Uri = "file:///repo/Counter.nwui".parse().expect("valid uri");
        let tmpl: Uri = "file:///repo/Page.TMPL".parse().expect("valid uri");
        let md: Uri = "file:///repo/README.md".parse().expect("valid uri");

        assert_eq!(LangId::from_uri(&nwui), Some(LangId::Template));
        assert_eq!(LangId::from_uri(&tmpl), Some(LangId::Template));
        assert_eq!(LangId::from_uri(&md), None);
        assert!(!LangId::Template.has_grammar());
        assert!(
            TsParsers::new()
                .parse(LangId::Template, "<p>{x}</p>", None)
                .is_err()
        );

        // Reset so other tests in the same process see default empty extensions.
        configure(&[]);
        assert_eq!(LangId::from_uri(&nwui), None);
    }
}
