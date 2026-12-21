/**
 * Reactive **Code Style Rules** view backed by `App.fixAllViolations` and the
 * generated [FIXALL-RULES-TABLE] (`fix-all-rules.generated.ts`). Implements
 * [FIXALL-VSCODE]. F# rules appear first.
 */
import * as vscode from 'vscode';
import {
  CMD_CODE_STYLE_FIX_ALL,
  CMD_CODE_STYLE_FIX_ALL_ENFORCE,
  CMD_FIX_ALL,
  VIEW_CODE_STYLE_RULES,
} from './constants.js';
import { ASSOCIATED_RULES, type AssociatedRule } from './fix-all-rules.generated.js';
import { countDiagnosticsByRule, runFixAllCommand } from './fix-all-ui.js';
import { hasExtension } from './paths';
import { isRecord } from './utils.js';
import type { App } from './app.js';

/** One row in the Code Style Rules view. */
export interface CodeStyleRuleNode {
  readonly fixKey: string;
  readonly rule: AssociatedRule;
  readonly violations: number;
}

/** Build ordered rows from the generated rule table and live diagnostic counts (F# first). */
export function buildCodeStyleRuleNodes(
  violations: ReadonlyMap<string, number>,
): CodeStyleRuleNode[] {
  const nodes: CodeStyleRuleNode[] = [];
  for (const association of ASSOCIATED_RULES) {
    const primary = association.rules[0];
    if (primary === undefined) continue;
    const count = violations.get(primary.diagnosticId.toUpperCase()) ?? 0;
    nodes.push({ fixKey: association.fixKey, rule: primary, violations: count });
  }
  return nodes;
}

/** Reactive tree provider for the Code Style Rules view ([FIXALL-VSCODE]). */
export class CodeStyleRulesProvider
  implements vscode.TreeDataProvider<CodeStyleRuleNode>, vscode.Disposable
{
  private readonly emitter = new vscode.EventEmitter<CodeStyleRuleNode | undefined>();
  public readonly onDidChangeTreeData = this.emitter.event;
  private readonly unsubscribe: () => void;

  constructor(private readonly app: App) {
    this.unsubscribe = app.fixAllViolations.subscribe(() => {
      this.emitter.fire(undefined);
    });
  }

  public getTreeItem(node: CodeStyleRuleNode): vscode.TreeItem {
    const item = new vscode.TreeItem(
      `${node.rule.diagnosticId} — ${node.rule.title}`,
      vscode.TreeItemCollapsibleState.None,
    );
    const noun = node.violations === 1 ? 'violation' : 'violations';
    item.description = `${String(node.violations)} ${noun} · ${node.rule.severity}`;
    item.tooltip = `${node.rule.language} · ${node.rule.diagnosticId}: ${node.rule.title}`;
    item.contextValue = 'codeStyleRule';
    item.iconPath = new vscode.ThemeIcon(node.violations > 0 ? 'warning' : 'pass');
    return item;
  }

  public getChildren(element?: CodeStyleRuleNode): CodeStyleRuleNode[] {
    return element === undefined ? buildCodeStyleRuleNodes(this.app.fixAllViolations.peek()) : [];
  }

  public dispose(): void {
    this.unsubscribe();
    this.emitter.dispose();
  }
}

/** Pick an anchor URI matching `language` from open diagnostics or the active editor. */
function anchorUriForLanguage(language: 'FSharp' | 'CSharp'): string | undefined {
  const ext = language === 'FSharp' ? '.fs' : '.cs';
  const active = vscode.window.activeTextEditor?.document.uri;
  if (active?.scheme === 'file' && hasExtension(active.fsPath, ext)) {
    return active.toString();
  }
  for (const [uri] of vscode.languages.getDiagnostics()) {
    if (uri.scheme === 'file' && hasExtension(uri.fsPath, ext)) return uri.toString();
  }
  return active?.scheme === 'file' ? active.toString() : undefined;
}

/** Narrow a tree-item command argument to a `CodeStyleRuleNode`. */
function isCodeStyleRuleNode(value: unknown): value is CodeStyleRuleNode {
  return (
    isRecord(value) &&
    typeof value.fixKey === 'string' &&
    isRecord(value.rule) &&
    typeof value.rule.title === 'string' &&
    (value.rule.language === 'FSharp' || value.rule.language === 'CSharp')
  );
}

/** Run Fix All (optionally enforcing) from a Code Style Rules row. */
async function runRowAction(app: App, node: unknown, enforce: boolean): Promise<void> {
  if (!isCodeStyleRuleNode(node)) return;
  const uri = anchorUriForLanguage(node.rule.language);
  if (uri === undefined) {
    void vscode.window.showWarningMessage(
      `Open a ${node.rule.language === 'FSharp' ? 'F#' : 'C#'} file in the solution before running Fix all.`,
    );
    return;
  }
  await runFixAllCommand(app, {
    uri,
    fixKey: node.fixKey,
    title: node.rule.title,
    scopes: ['document', 'project', 'solution'],
    scope: 'solution',
    enforce,
  });
}

/** Register `sharplsp.fixAll`, the Code Style Rules view, and its row actions ([FIXALL-VSCODE]). */
export function registerFixAll(app: App, context: vscode.ExtensionContext): void {
  const syncCounts = (): void => {
    app.fixAllViolations.value = countDiagnosticsByRule(vscode.languages.getDiagnostics());
  };
  syncCounts();
  const provider = new CodeStyleRulesProvider(app);
  const view = vscode.window.createTreeView(VIEW_CODE_STYLE_RULES, {
    treeDataProvider: provider,
  });
  context.subscriptions.push(
    provider,
    view,
    vscode.languages.onDidChangeDiagnostics(syncCounts),
    vscode.commands.registerCommand(CMD_FIX_ALL, async (arg: unknown) => {
      await runFixAllCommand(app, arg);
    }),
    vscode.commands.registerCommand(CMD_CODE_STYLE_FIX_ALL, async (node: unknown) => {
      await runRowAction(app, node, false);
    }),
    vscode.commands.registerCommand(CMD_CODE_STYLE_FIX_ALL_ENFORCE, async (node: unknown) => {
      await runRowAction(app, node, true);
    }),
  );
}
