import { MarkdownString } from 'vscode';
import { projectLoadStateFor, type ProjectLoadState } from './load-progress.js';
import { type ExplorerNode, NodeType } from './tree-nodes.js';
import type { App } from './app.js';

// ── Tooltip ──────────────────────────────────────────────────────

/** Context values for tree item menus, keyed by symbol kind. */
export const SYMBOL_CONTEXT_VALUES: Readonly<Record<string, string>> = {
  Class: 'symbol.class',
  Struct: 'symbol.struct',
  Interface: 'symbol.interface',
  Enum: 'symbol.enum',
  Record: 'symbol.record',
  Method: 'symbol.method',
  Constructor: 'symbol.constructor',
  Property: 'symbol.property',
  Field: 'symbol.field',
  Event: 'symbol.event',
  Constant: 'symbol.constant',
  EnumMember: 'symbol.enumMember',
  Namespace: 'symbol.namespace',
  Function: 'symbol.delegate',
};

/**
 * Build a tooltip for non-symbol nodes (projects, NuGet packages, project refs, proofs).
 * Symbol nodes use the LSP hover provider (same as code editor hover).
 */
export function buildNonSymbolTooltip(app: App, node: ExplorerNode): MarkdownString | undefined {
  if (node.nodeType === NodeType.Project) return buildProjectTooltip(app, node);
  if (node.nodeType === NodeType.NuGetPackage) {
    const version = typeof node.description === 'string' ? node.description : '';
    return new MarkdownString(`**NuGet Package**\n\n\`${node.sortName}\` ${version}`);
  }
  if (node.nodeType === NodeType.ProjectRef) {
    return new MarkdownString(`**Project Reference**\n\n\`${node.sortName}\``);
  }
  if (node.nodeType === NodeType.ProofFolder) {
    const count = node.children.length;
    return new MarkdownString(`**Formal Verification Proofs**\n\n${String(count)} file(s)`);
  }
  if (node.nodeType === NodeType.ProofFile) {
    return new MarkdownString(`**Formal Verification Proof**\n\n\`${node.sortName}\``);
  }
  return undefined;
}

function buildProjectTooltip(app: App, node: ExplorerNode): MarkdownString | undefined {
  if (node.projectFilePath === undefined) return undefined;
  const loadState = projectLoadStateFor(app.loadProgress.value, node.projectFilePath);
  if (loadState === undefined || loadState.phase === 'loaded') return undefined;
  return formatProjectLoadTooltip(loadState);
}

function formatProjectLoadTooltip(loadState: ProjectLoadState): MarkdownString {
  if (loadState.phase === 'failed') {
    const detail = loadState.message !== undefined ? `\n\n${loadState.message}` : '';
    return new MarkdownString(`**Project load failed** — \`${loadState.name}\`${detail}`);
  }
  const verb = loadState.phase === 'restoring' ? 'Restoring packages' : 'Loading project';
  return new MarkdownString(`**${verb}…** — \`${loadState.name}\``);
}
