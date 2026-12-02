// Tests [PROFILER-SHARED-LIBRARY-VSCODE] + [PROF-UI-MEMORY]: every canvas webview
// HTML builder bundled through the exact production esbuild config.
import { buildMemoryDashboardHtml } from '@nimblesite/lsp-profiler-ui/out/src/memory-dashboard-html';
import { buildRefGraphHtml } from '@nimblesite/lsp-profiler-ui/out/src/memory-ref-graph';
import { FLAME_SCRIPT } from '@nimblesite/lsp-profiler-ui/out/src/flame-script';

export { buildMemoryDashboardHtml, buildRefGraphHtml, FLAME_SCRIPT };
