/**
 * Generic "Add a Guarantee" wizard (`sharplsp.verify.add`).
 * Lists F# projects first, reads every available proof system strictly from the
 * host's `VerifierInfo` (sorted A–Z by display name, nothing preselected),
 * delegates the starter proof to `sharplsp/verify/add`,
 * opens the proof beside the editor and checks it, for which the host installs a
 * missing tool. Where it does not, one non-executing **Set Up** action is offered.
 * Implements [VERIFY-UI-WIZARD], [VERIFY-INSTALL], [VERIFY-GENERIC-NO-IDS], [VERIFY-GENERIC-NEUTRAL].
 */
import * as vscode from 'vscode';
import type { LanguageClient } from 'vscode-languageclient/node';
import type { verify } from '@nimblesite/lsp-profiler-ui';
import { CMD_VERIFY_ADD } from './constants.js';
import * as log from './log.js';
import {
  directoryOf,
  fileNameOf,
  fileStemOf,
  hasExtension,
  isProjectFile,
  resolvePath,
} from './paths.js';
import {
  fetchVerifierCapabilities,
  type ListedVerifier,
  openProof,
  owningProjectOf,
} from './proof-files.js';
import { solutionProjects } from './solution.js';
import type { ExplorerNode } from './tree-nodes.js';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

export type TargetKind = 'fsharp' | 'csharp';

export interface WizardTarget {
  readonly label: string;
  readonly description: string;
  readonly directory: string;
  readonly projectPath: string;
  readonly kind: TargetKind;
}

interface TargetPickItem extends vscode.QuickPickItem {
  readonly target: WizardTarget;
}

export interface VerifierPickItem extends vscode.QuickPickItem {
  readonly verifier: ListedVerifier;
}

/** Response returned by the host's `sharplsp/verify/add` request ([VERIFY-UI-WIZARD]). */
export interface AddVerificationResult {
  readonly verifyFile: string;
  readonly openFile: string;
  readonly created: readonly string[];
}

/** Order wizard targets F# first (`.fsproj`), then C# (`.csproj`). */
export function discoverWizardTargets(projectPaths: readonly string[]): readonly WizardTarget[] {
  const fsharp = projectPaths
    .filter((file) => hasExtension(file, '.fsproj'))
    .sort((a, b) => fileStemOf(a).localeCompare(fileStemOf(b)))
    .map((file) => projectTarget(file, 'fsharp'));
  const csharp = projectPaths
    .filter((file) => hasExtension(file, '.csproj'))
    .sort((a, b) => fileStemOf(a).localeCompare(fileStemOf(b)))
    .map((file) => projectTarget(file, 'csharp'));
  return [...fsharp, ...csharp];
}

/** Build neutral single-pick items sorted A–Z by display name, with nothing preselected. */
export function buildVerifierPickItems(
  verifiers: readonly ListedVerifier[],
): readonly VerifierPickItem[] {
  return [...verifiers]
    .sort((a, b) => a.display_name.localeCompare(b.display_name))
    .map((verifier) => ({
      label: verifier.display_name,
      description: toolState(verifier),
      detail: verifier.install === 'unsupported' ? verifier.install_hint : verifier.summary,
      picked: false,
      verifier,
    }));
}

/** What picking `verifier` leads to, said before it is picked ([VERIFY-UI-WIZARD]). */
function toolState(verifier: ListedVerifier): string {
  if (verifier.available) return '$(check) Installed';
  if (verifier.install === 'automatic') return '$(cloud-download) Installs automatically';
  if (verifier.install === 'unsupported') return '$(circle-slash) Not available';
  return '$(tools) Set up';
}

/** Register the `sharplsp.verify.add` guided wizard command. */
export function registerVerifyWizard(app: App, context: vscode.ExtensionContext): void {
  context.subscriptions.push(
    vscode.commands.registerCommand(
      CMD_VERIFY_ADD,
      async (node?: ExplorerNode) => await runAddVerificationWizard(app, node),
    ),
  );
}

/** Run the generic Add a Guarantee wizard (F# projects first, single neutral system pick). */
export async function runAddVerificationWizard(
  app: App,
  contextNode?: ExplorerNode,
): Promise<string | undefined> {
  const target = await resolveWizardTarget(app, contextNode);
  if (target === undefined) return undefined;
  const lsp = app.client.peek();
  if (lsp === undefined) {
    void vscode.window.showErrorMessage(
      'Add a Guarantee failed: the SharpLsp server is not running.',
    );
    return undefined;
  }
  const chosen = await pickVerifier(app, lsp, target);
  if (chosen === undefined) return undefined;
  return await applyWizardSelection(app, lsp, target, chosen);
}

/** Resolve the owning workspace folder for `target`, supporting multi-root workspaces. */
function workspaceRootForTarget(target: WizardTarget): string {
  return (
    vscode.workspace.getWorkspaceFolder(vscode.Uri.file(target.directory))?.uri.fsPath ??
    vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ??
    target.directory
  );
}

/** Ask the host to write the chosen verifier's starter proof and see that it runs. */
export async function addVerification(
  lsp: LanguageClient,
  workspaceRoot: string,
  projectPath: string,
  verifier: string,
): Promise<AddVerificationResult> {
  return await lsp.sendRequest<AddVerificationResult>('sharplsp/verify/add', {
    workspaceRoot,
    projectPath,
    verifier,
  });
}

/**
 * Offer one **Set Up** action for an uninstalled verifier. A command hint is
 * placed into an integrated terminal WITHOUT executing it; a URL opens in the
 * browser so the user always stays in control.
 */
export async function offerVerifierSetup(verifier: verify.Wire.VerifierInfo): Promise<void> {
  const hint = verifier.install_hint.trim();
  const message = `${verifier.display_name} was added, but its tool is not installed yet.`;
  if (hint === '') {
    void vscode.window.showInformationMessage(message);
    return;
  }
  const choice = await vscode.window.showInformationMessage(message, 'Set Up');
  if (choice !== 'Set Up') return;
  if (/^https?:\/\//i.test(hint)) {
    await vscode.env.openExternal(vscode.Uri.parse(hint));
    return;
  }
  const terminal = vscode.window.createTerminal({ name: `${verifier.display_name} Setup` });
  terminal.show(true);
  terminal.sendText(hint, false);
}

// ── Internal helpers ─────────────────────────────────────────────

async function resolveWizardTarget(
  app: App,
  contextNode?: ExplorerNode,
): Promise<WizardTarget | undefined> {
  const implicit = resolveImplicitTarget(app, contextNode);
  if (implicit !== undefined) return implicit;
  const targets = discoverWizardTargets(solutionProjects(app));
  if (targets.length === 0) {
    void vscode.window.showWarningMessage('Open a C# or F# project before adding a guarantee.');
    return undefined;
  }
  const [only] = targets;
  if (targets.length === 1 && only !== undefined) return only;
  const items: TargetPickItem[] = targets.map((target) => ({
    label: target.label,
    description: target.description,
    detail: target.directory,
    target,
  }));
  const picked = await vscode.window.showQuickPick(items, {
    title: 'Add a Guarantee — Select Project',
    placeHolder: 'Choose an F# or C# project',
  });
  return picked?.target;
}

function resolveImplicitTarget(app: App, contextNode?: ExplorerNode): WizardTarget | undefined {
  if (contextNode?.projectFilePath !== undefined && isProjectFile(contextNode.projectFilePath)) {
    return targetFromProjectPath(contextNode.projectFilePath);
  }
  const activeUri = vscode.window.activeTextEditor?.document.uri;
  if (activeUri?.scheme !== 'file') return undefined;
  const owner = owningProjectOf(activeUri.fsPath, solutionProjects(app));
  return owner === undefined ? undefined : targetFromProjectPath(owner);
}

function projectTarget(projectPath: string, kind: TargetKind): WizardTarget {
  const absolute = resolvePath(projectPath);
  return {
    label: fileStemOf(absolute),
    description: `${kind === 'fsharp' ? 'F#' : 'C#'} (${fileNameOf(absolute)})`,
    directory: directoryOf(absolute),
    projectPath: absolute,
    kind,
  };
}

function targetFromProjectPath(projectPath: string): WizardTarget {
  return projectTarget(projectPath, hasExtension(projectPath, '.fsproj') ? 'fsharp' : 'csharp');
}

async function pickVerifier(
  app: App,
  lsp: LanguageClient,
  target: WizardTarget,
): Promise<ListedVerifier | undefined> {
  let verifiers: readonly ListedVerifier[];
  try {
    verifiers = await fetchVerifierCapabilities(app, lsp);
  } catch (error) {
    const message = getErrorMessage(error);
    log.warn(app, `Failed to list verifiers: ${message}`);
    void vscode.window.showErrorMessage(`Add a Guarantee failed: ${message}`);
    return undefined;
  }
  const items = buildVerifierPickItems(verifiers);
  if (items.length === 0) {
    void vscode.window.showWarningMessage('No verification engines were reported by the server.');
    return undefined;
  }
  const picked = await vscode.window.showQuickPick(items, {
    title: `Add a Guarantee to ${target.label}`,
    placeHolder: 'Choose a verification system',
  });
  if (picked?.verifier.install === 'unsupported') {
    void vscode.window.showWarningMessage(`${picked.verifier.install_hint}.`);
    return undefined;
  }
  return picked?.verifier;
}

async function applyWizardSelection(
  app: App,
  lsp: LanguageClient,
  target: WizardTarget,
  chosen: ListedVerifier,
): Promise<string | undefined> {
  if (!vscode.workspace.isTrusted) {
    void vscode.window.showWarningMessage('Trust this workspace before adding a guarantee.');
    return undefined;
  }
  const workspaceRoot = workspaceRootForTarget(target);
  try {
    const result = await addVerification(lsp, workspaceRoot, target.projectPath, chosen.id);
    return await finishWizardSelection(app, result, chosen);
  } catch (error) {
    const message = getErrorMessage(error);
    log.warn(app, `Add a Guarantee failed: ${message}`);
    void vscode.window.showErrorMessage(`Add a Guarantee failed: ${message}`);
    return undefined;
  }
}

async function finishWizardSelection(
  app: App,
  result: AddVerificationResult,
  chosen: ListedVerifier,
): Promise<string> {
  // The proof opening beside the code with its verdict says it all: no message on success.
  await openProof(app, result.openFile);
  const ready = chosen.available || chosen.install === 'automatic';
  if (ready) await checkNewProof(app, result.verifyFile, chosen);
  else await offerVerifierSetup(chosen);
  return result.openFile;
}

async function checkNewProof(app: App, filePath: string, chosen: ListedVerifier): Promise<void> {
  try {
    await app.verifyUi.peek()?.ui.verifyFile(filePath);
  } catch (error) {
    const message = getErrorMessage(error);
    log.warn(app, `New proof not checked: ${message}`);
    void vscode.window.showErrorMessage(
      `${chosen.display_name} could not check the new proof: ${message}`,
    );
  }
}
