/**
 * Centralized reactive store for extension activation handles and Solution
 * Explorer view state ([VSCODE-REACTIVITY-STATE]).
 */
import type { Memento, Terminal } from 'vscode';
import type { SharpLspProfiler } from './profiler-host.js';
import { Signal } from './signals.js';
import type { SharpLspStatusBar } from './status.js';
import type { ShownFramework, TargetFrameworkUi } from './target-framework.js';
import type { SharpLspTestController } from './testing.js';
import type { SolutionExplorerProvider } from './tree.js';
import type { ExplorerNode } from './tree-nodes.js';
import type { TutorialApi } from './tutorial/register.js';

/** Workspace-scoped memento from the current activation. */
export const workspaceMemory = new Signal<Memento | undefined>(undefined);

/** Active SharpLsp status bar item. */
export const statusBar = new Signal<SharpLspStatusBar | undefined>(undefined);

/** Active Solution Explorer tree data provider. */
export const explorerProvider = new Signal<SolutionExplorerProvider | undefined>(undefined);

/** Active profiler UI host handle. */
export const profilerUi = new Signal<SharpLspProfiler | undefined>(undefined);

/** Active Test Explorer controller. */
export const testController = new Signal<SharpLspTestController | undefined>(undefined);

/** The live F# Interactive terminal used by all FSI commands. */
export const fsiTerminal = new Signal<Terminal | undefined>(undefined);

/** Which server is current and which documents it has been sent. */
export interface OpenDocumentSync {
  readonly session: number;
  readonly synced: ReadonlySet<string>;
}

export function createDocumentSync(): Signal<OpenDocumentSync> {
  return new Signal<OpenDocumentSync>({ session: 0, synced: new Set() });
}

/** The language client's current document synchronization state. */
export const openDocumentSync = createDocumentSync();

/** Active target framework selector UI. */
export const targetFrameworks = new Signal<TargetFrameworkUi | undefined>(undefined);

/** The last server context for the focused document. */
export const shownFramework = new Signal<ShownFramework | undefined>(undefined);

/** The current framework read and scheduled retry, invalidated on focus changes. */
export const frameworkRead = new Signal<{
  readonly generation: number;
  readonly retry: NodeJS.Timeout | undefined;
}>({ generation: 0, retry: undefined });

/** Active interactive tutorial API handle. */
export const tutorial = new Signal<TutorialApi | undefined>(undefined);

/** URI string of the currently focused text editor (`undefined` when none). */
export const activeEditorUri = new Signal<string | undefined>(undefined);

/** Whether the Solution Explorer tree view is currently visible. */
export const explorerVisible = new Signal<boolean>(false);

/** Whether `sharplsp.solutionExplorer.autoReveal` is enabled. */
export const autoRevealEnabled = new Signal<boolean>(true);

/** Current selection in the Solution Explorer tree view. */
export const treeSelection = new Signal<readonly ExplorerNode[]>([]);
