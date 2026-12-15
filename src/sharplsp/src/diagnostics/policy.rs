//! Diagnostic presentation policy. Implements [DIAG-CONFIG].

use lsp_types::Diagnostic;

use crate::config::DiagnosticsConfig;
use crate::host_state::Host;

/// Read the authoritative session policy without retaining another configuration copy.
pub(super) fn configured(host: &Host, diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let config = crate::pull_diagnostics::state::configuration(host);
    apply(diagnostics.into_iter(), &config)
}

/// Filter before limiting each file, preserving compiler order and unlimited zero.
pub(super) fn apply(
    diagnostics: impl Iterator<Item = Diagnostic>,
    config: &DiagnosticsConfig,
) -> Vec<Diagnostic> {
    let limit = if config.max_per_file == 0 {
        usize::MAX
    } else {
        config.max_per_file
    };
    diagnostics
        .filter(|diagnostic| {
            diagnostic
                .severity
                .is_none_or(|severity| severity <= config.min_severity.lsp())
        })
        .take(limit)
        .collect()
}
