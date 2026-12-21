/**
 * Native VS Code QuickPick, cancellable progress, and result actions for
 * `sharplsp.fixAll` ([FIXALL-VSCODE]). Zero module state: live busy/violation
 * state lives on `App` Signals.
 */
import * as fs from 'node:fs';
import * as vscode from 'vscode';
import { ExecuteCommandRequest } from 'vscode-languageclient/node';
import { reportCodeActionFailure } from './code-action-failures.js';
import { CMD_FIX_ALL } from './constants.js';
import {
  findFixAllAssociation,
  type AssociatedRule,
  type FixRuleAssociation,
} from './fix-all-rules.generated.js';
import { info } from './log.js';
import { joinPath } from './paths';
import { getErrorMessage, isRecord } from './utils.js';
import type { App } from './app.js';

/** Argument the host's `Fix all: <title>…` code action passes to `sharplsp.fixAll`. */
export interface FixAllCommandArgument {
  readonly uri: string;
  readonly fixKey: string;
  readonly title: string;
  readonly scopes: readonly string[];
  readonly scope?: string;
  readonly enforce?: boolean;
}

/** One option in the single Fix All QuickPick: either a scope choice or a rule toggle. */
export interface FixAllPickItem extends vscode.QuickPickItem {
  readonly itemKind: 'scope' | 'rule' | 'separator';
  readonly scopeValue?: string;
  readonly diagnosticId?: string;
  readonly opposing?: boolean;
}

/** Outcome returned by the host's `sharplsp.fixAll` command. */
export interface FixAllServerResult {
  readonly message: string;
  readonly fixed?: number;
  readonly files?: number;
  readonly remaining?: number;
  readonly editorConfigPath?: string;
}

/** Format a scope id (`document`, `project`, `solution`) for display. */
export function capitalizeScope(scope: string): string {
  return scope.length === 0 ? scope : `${scope[0]?.toUpperCase() ?? ''}${scope.slice(1)}`;
}

/** Extract the string diagnostic code from a VS Code diagnostic, if present. */
export function diagnosticCodeOf(diagnostic: vscode.Diagnostic): string | undefined {
  const { code } = diagnostic;
  if (typeof code === 'string') return code;
  if (typeof code === 'number') return String(code);
  if (isRecord(code) && (typeof code.value === 'string' || typeof code.value === 'number')) {
    return String(code.value);
  }
  return undefined;
}

/** Count live diagnostics per uppercase rule ID across all open/reported URIs. */
export function countDiagnosticsByRule(
  entries: readonly (readonly [vscode.Uri, readonly vscode.Diagnostic[]])[],
): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  for (const [, diagnostics] of entries) {
    for (const diagnostic of diagnostics) {
      const code = diagnosticCodeOf(diagnostic)?.toUpperCase();
      if (code !== undefined && code.length > 0) {
        counts.set(code, (counts.get(code) ?? 0) + 1);
      }
    }
  }
  return counts;
}

/** Describe one associated rule in the QuickPick; opposing (`None`) rules are marked explicitly. */
function rulePickItem(rule: AssociatedRule, defaultPicked: boolean): FixAllPickItem {
  const opposing = rule.severity === 'None';
  const status = opposing ? 'will be turned off' : `enforce as ${rule.severity.toLowerCase()}`;
  return {
    itemKind: 'rule',
    diagnosticId: rule.diagnosticId,
    opposing,
    label: `${rule.diagnosticId}: ${rule.title}`,
    description: status,
    picked: defaultPicked && !opposing,
  };
}

/** Build the single QuickPick list: scopes above a separator, associated rules below. */
export function buildFixAllQuickPickItems(
  scopes: readonly string[],
  association: FixRuleAssociation | undefined,
): FixAllPickItem[] {
  const items: FixAllPickItem[] = scopes.map((scope, index) => ({
    itemKind: 'scope',
    scopeValue: scope,
    label: capitalizeScope(scope),
    description: 'Scope',
    picked: index === 0,
  }));
  if (association === undefined || association.rules.length === 0) {
    return items;
  }
  items.push({
    itemKind: 'separator',
    label: 'Associated rules to enforce',
    kind: vscode.QuickPickItemKind.Separator,
  });
  for (const [index, rule] of association.rules.entries()) {
    items.push(rulePickItem(rule, index === 0));
  }
  return items;
}

/** Narrowest-to-broadest scope rank so multi-select picks never depend on array order. */
const SCOPE_RANK: readonly string[] = [
  'occurrence',
  'containingMember',
  'containingType',
  'document',
  'project',
  'solution',
];

function scopeRank(scope: string): number {
  const rank = SCOPE_RANK.indexOf(scope);
  return rank >= 0 ? rank : -1;
}

/** Extract the broadest chosen scope and enforce flag from a multi-select QuickPick selection. */
export function parseFixAllSelection(
  picked: readonly FixAllPickItem[],
  scopes: readonly string[],
): { readonly scope: string; readonly enforce: boolean } | undefined {
  if (picked.length === 0) return undefined;
  const scopeItems = picked.filter(
    (item) => item.itemKind === 'scope' && item.scopeValue !== undefined,
  );
  const broadest = scopeItems.reduce<string | undefined>((best, item) => {
    const candidate = item.scopeValue;
    if (candidate === undefined) return best;
    return best === undefined || scopeRank(candidate) > scopeRank(best) ? candidate : best;
  }, undefined);
  const scope = broadest ?? scopes[0];
  if (scope === undefined) return undefined;
  const enforce = picked.some((item) => item.itemKind === 'rule' && item.opposing !== true);
  return { scope, enforce };
}

/** Narrow an unknown VS Code command payload to a valid `FixAllCommandArgument`. */
export function parseFixAllArgument(raw: unknown): FixAllCommandArgument | undefined {
  if (!isRecord(raw)) return undefined;
  const { uri, fixKey, title, scopes, scope, enforce } = raw;
  if (typeof uri !== 'string' || typeof fixKey !== 'string' || typeof title !== 'string') {
    return undefined;
  }
  if (!Array.isArray(scopes) || !scopes.every((s): s is string => typeof s === 'string')) {
    return undefined;
  }
  return {
    uri,
    fixKey,
    title,
    scopes,
    ...(typeof scope === 'string' ? { scope } : {}),
    ...(typeof enforce === 'boolean' ? { enforce } : {}),
  };
}

/** Prompt once for scope + associated rule enforcement when not pre-selected. */
async function promptFixAll(
  argument: FixAllCommandArgument,
): Promise<{ readonly scope: string; readonly enforce: boolean } | undefined> {
  if (argument.scope !== undefined && argument.enforce !== undefined) {
    return { scope: argument.scope, enforce: argument.enforce };
  }
  const association = findFixAllAssociation(argument.fixKey);
  const items = buildFixAllQuickPickItems(argument.scopes, association);
  const picked = await vscode.window.showQuickPick(items, {
    title: `Fix all: ${argument.title}`,
    placeHolder: 'Choose a scope and optionally keep associated rules checked to enforce',
    canPickMany: true,
  });
  return picked === undefined ? undefined : parseFixAllSelection(picked, argument.scopes);
}

/** Resolve the `.editorconfig` to open from the server result or workspace root. */
function editorConfigTarget(result: FixAllServerResult): string | undefined {
  if (result.editorConfigPath !== undefined && fs.existsSync(result.editorConfigPath)) {
    return result.editorConfigPath;
  }
  const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  if (root === undefined) return undefined;
  const fallback = joinPath(root, '.editorconfig');
  return fs.existsSync(fallback) ? fallback : undefined;
}

/** Offer `Show Changes` and `Open .editorconfig` buttons after Fix All finishes ([FIXALL-VSCODE]). */
async function showFixAllOutcome(result: FixAllServerResult): Promise<void> {
  const editorConfig = editorConfigTarget(result);
  const buttons: string[] = [];
  if (result.fixed === undefined || result.fixed > 0) buttons.push('Show Changes');
  if (editorConfig !== undefined) buttons.push('Open .editorconfig');
  const clicked = await vscode.window.showInformationMessage(result.message, ...buttons);
  if (clicked === 'Show Changes') {
    await vscode.commands.executeCommand('workbench.view.scm');
  } else if (clicked === 'Open .editorconfig' && editorConfig !== undefined) {
    const doc = await vscode.workspace.openTextDocument(vscode.Uri.file(editorConfig));
    await vscode.window.showTextDocument(doc);
  }
}

/** Execute `sharplsp.fixAll` with QuickPick, cancellable progress, and result actions. */
export async function runFixAllCommand(app: App, raw: unknown): Promise<void> {
  const argument = parseFixAllArgument(raw);
  if (argument === undefined) return;
  const chosen = await promptFixAll(argument);
  if (chosen === undefined) return;
  const client = app.client.value;
  if (client === undefined) {
    await reportCodeActionFailure(app, argument.title, 'the language server is not running');
    return;
  }
  const setBusy = (busy: boolean): void => {
    app.fixAllBusy.value = busy;
  };
  const state = { cancelled: false };
  setBusy(true);
  try {
    const payload = { ...argument, scope: chosen.scope, enforce: chosen.enforce };
    const outcome = await vscode.window.withProgress(
      {
        location: vscode.ProgressLocation.Notification,
        title: `Fix all: ${argument.title}`,
        cancellable: true,
      },
      async (_progress, token) => {
        const sub = token.onCancellationRequested(() => {
          state.cancelled = true;
        });
        try {
          return await client.sendRequest<FixAllServerResult>(
            ExecuteCommandRequest.method,
            { command: CMD_FIX_ALL, arguments: [payload] },
            token,
          );
        } finally {
          sub.dispose();
        }
      },
    );
    info(app, `${argument.title}: ${outcome.message}`);
    await showFixAllOutcome(outcome);
  } catch (error: unknown) {
    if (state.cancelled) {
      info(app, `${argument.title}: cancelled by user`);
    } else {
      await reportCodeActionFailure(app, argument.title, getErrorMessage(error));
    }
  } finally {
    setBusy(false);
  }
}
