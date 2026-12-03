//! Where the .NET engine writes its heap graphs. Issue #664: a 930 MB graph
//! landed inside the user's repository under `.sharplsp/profiles`.
//!
//! Graphs are the engine's working data, not exports the user opens, so they
//! go to the per-user temp directory (which the OS prunes) while CPU and memory
//! exports stay under `[profiler].output_directory`.

use std::path::PathBuf;

/// The graph directory under the per-user temp directory.
const GRAPHS_UNDER_TEMP: &str = "sharplsp/heap-graphs";

/// Where heap graphs go, for every workspace: never inside one.
pub fn heap_graph_directory() -> PathBuf {
    std::env::temp_dir().join(GRAPHS_UNDER_TEMP)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code — panics are the correct failure mode"
)]
mod tests {
    use super::heap_graph_directory;
    use crate::config::ProfilerConfig;

    /// #664: heap graphs never land inside the user's workspace or its export directory.
    #[test]
    fn heap_graphs_stay_out_of_the_workspace_while_exports_keep_their_directory() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let exports = root.join(ProfilerConfig::default().output_directory);
        let graphs = heap_graph_directory();
        assert!(
            !graphs.starts_with(root),
            "graphs {graphs:?} are inside the workspace"
        );
        assert!(
            !graphs.starts_with(&exports),
            "graphs {graphs:?} are inside the exports"
        );
        assert!(graphs.is_absolute(), "graphs {graphs:?} must be absolute");
        assert!(
            graphs.starts_with(std::env::temp_dir()),
            "graphs {graphs:?} live where the OS prunes"
        );
        assert_eq!(graphs, heap_graph_directory(), "one stable location");
        assert!(
            exports.starts_with(root),
            "CPU and memory exports stay in the workspace"
        );
    }
}
