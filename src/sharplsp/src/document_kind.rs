//! What an opened document is, decided before any workspace is created: its
//! extension plus the project cone, never its content. Implements
//! [SCRIPT-DETECT].

use std::path::Path;

use crate::paths;
use crate::templates::Templates;

/// The compiler engine that reads a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// Roslyn.
    CSharp,
    /// FSharp.Compiler.Service.
    FSharp,
}

impl Engine {
    /// The engine whose code `path` is, by extension alone: a project, a source,
    /// a script or a Razor view. Implements [SIDECAR-LANGUAGE-GATE].
    pub fn of_language(path: &Path) -> Option<Self> {
        match paths::extension_key(path).as_deref() {
            Some("CS" | "CSX" | "CSPROJ" | "RAZOR" | "CSHTML") => Some(Self::CSharp),
            Some("FS" | "FSI" | "FSX" | "FSSCRIPT" | "FSPROJ") => Some(Self::FSharp),
            _ => None,
        }
    }

    /// The engine whose code `path` is, counting the `#line`-mapped files that
    /// `templates` configures. Implements [SIDECAR-LANGUAGE-GATE].
    pub(crate) fn of_file(path: &Path, templates: &Templates) -> Option<Self> {
        Self::of_language(path).or_else(|| {
            let key = paths::extension_key(path)?;
            templates.holds(&key).then_some(Self::CSharp)
        })
    }

    /// The engine that owns diagnostics and LSP routing for `path`:
    /// its language's engine when `path` belongs to C# or F# (including
    /// configured template files and `fsharplint.json`), else Roslyn for
    /// shared build/policy inputs (`.sln`, `.slnx`, `.props`, `.targets`,
    /// `.editorconfig`, `.globalconfig`, `global.json`, `nuget.config`,
    /// `project.assets.json`, `sharplsp.toml`), and `None` for files no compiler reads (#670).
    /// Implements [SIDECAR-LANGUAGE-GATE] and [DIAG-CATEGORIES-COMPILER].
    pub(crate) fn of_diagnostic_input(path: &Path, templates: &Templates) -> Option<Self> {
        Self::of_file(path, templates).or_else(|| {
            if paths::has_file_name(path, "fsharplint.json") {
                Some(Self::FSharp)
            } else if paths::is_diagnostic_input(path) {
                Some(Self::CSharp)
            } else {
                None
            }
        })
    }

    /// The engine that owns `uri`, decoding `file://` URIs through the
    /// centralized path module and falling back to the raw URI string for
    /// non-file schemes (#670). Implements [SIDECAR-LANGUAGE-GATE].
    pub(crate) fn of_uri(uri: &lsp_types::Uri, templates: &Templates) -> Option<Self> {
        let raw = uri.as_str();
        let path = paths::uri_to_path(raw).unwrap_or_else(|_| raw.to_string());
        Self::of_diagnostic_input(Path::new(&path), templates)
    }
}

/// The one kind every opened document resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    /// A project or solution in its cone owns it. [SCRIPT-CONE]
    ProjectOwned(Engine),
    /// A `.cs` no project owns: a file-based app.
    CSharpFileBasedApp,
    /// A `.csx`; never project-owned.
    CSharpScript,
    /// A `.fsx` or `.fsscript`; never project-owned.
    FSharpScript,
    /// A `.fs` no project owns, checked in its own context like a script.
    FSharpLooseSource,
    /// A `.fsi` no project owns: syntax-only. [SCRIPT-FSX-FSI]
    FSharpSignature,
    /// Anything else; it never initializes or latches a workspace.
    Unsupported,
}

impl DocumentKind {
    /// Classify `document`, searching its cone no further than `workspace_root`.
    pub fn of(document: &Path, workspace_root: Option<&Path>) -> Self {
        let owned = || paths::cone_owner(document, workspace_root).is_some();
        match paths::extension_key(document).as_deref() {
            Some("CSX") => Self::CSharpScript,
            Some("FSX" | "FSSCRIPT") => Self::FSharpScript,
            Some("CS") if owned() => Self::ProjectOwned(Engine::CSharp),
            Some("CS") => Self::CSharpFileBasedApp,
            Some("FS" | "FSI") if owned() => Self::ProjectOwned(Engine::FSharp),
            Some("FS") => Self::FSharpLooseSource,
            Some("FSI") => Self::FSharpSignature,
            _ => Self::Unsupported,
        }
    }

    /// The engine that opens a workspace for this kind; none for a document
    /// no compiler reads.
    pub const fn engine(self) -> Option<Engine> {
        match self {
            Self::ProjectOwned(engine) => Some(engine),
            Self::CSharpFileBasedApp | Self::CSharpScript => Some(Engine::CSharp),
            Self::FSharpScript | Self::FSharpLooseSource => Some(Engine::FSharp),
            Self::FSharpSignature | Self::Unsupported => None,
        }
    }
}

#[cfg(test)]
#[path = "document_kind_tests.rs"]
mod tests;
