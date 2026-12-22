/**
 * Go to Proof Definition: from a generated or linked F# or C# test in the
 * Test Explorer back to the formal proof definition it checks. The host
 * resolves the link from the syntax tree and workspace manifests
 * (`sharplsp/proofOrigin`); this module only asks and opens. A passing test is
 * never a proof.
 *
 * Implements [VERIFY-UI-TEST-EXPLORER], [VERIFY-GENERIC-NO-IDS].
 */
import * as vscode from 'vscode';
import * as log from './log.js';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

export const CMD_GO_TO_PROOF = 'sharplsp.test.goToProofDefinition';

/** The host's answer: the book, the zero-based equation line, the definition's name. */
export interface ProofOrigin {
  readonly uri: string;
  readonly line: number;
  readonly definition: string;
}

/** The proof definition behind the test declared at `uri` on zero-based `line`. */
export async function proofOriginOf(
  app: App,
  uri: vscode.Uri,
  line: number,
): Promise<ProofOrigin | undefined> {
  const lsp = app.client.value;
  if (lsp === undefined) return undefined;
  const origin = await lsp.sendRequest<ProofOrigin | null>('sharplsp/proofOrigin', {
    uri: uri.toString(),
    line,
  });
  return origin ?? undefined;
}

/** Open the equation behind `item`, selecting its line; undefined when it has none. */
export async function goToProofDefinition(
  app: App,
  item: vscode.TestItem | undefined,
): Promise<vscode.TextEditor | undefined> {
  if (item?.uri === undefined || item.range === undefined) {
    void vscode.window.showInformationMessage('This test has no source to trace to a proof.');
    return undefined;
  }
  try {
    const origin = await proofOriginOf(app, item.uri, item.range.start.line);
    if (origin === undefined) {
      void vscode.window.showInformationMessage(`${item.label} has no linked proof definition.`);
      return undefined;
    }
    const doc = await vscode.workspace.openTextDocument(vscode.Uri.parse(origin.uri));
    const line = doc.lineAt(Math.min(origin.line, doc.lineCount - 1)).range;
    return await vscode.window.showTextDocument(doc, { selection: line });
  } catch (error) {
    log.warn(app, `Go to Proof Definition failed: ${getErrorMessage(error)}`);
    void vscode.window.showErrorMessage(`Go to Proof Definition failed: ${getErrorMessage(error)}`);
    return undefined;
  }
}

/** Register the Test Explorer item command. */
export function registerGoToProof(app: App, context: vscode.ExtensionContext): void {
  context.subscriptions.push(
    vscode.commands.registerCommand(
      CMD_GO_TO_PROOF,
      async (item: vscode.TestItem | undefined) => await goToProofDefinition(app, item),
    ),
  );
}
