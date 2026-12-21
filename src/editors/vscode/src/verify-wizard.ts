/**
 * Guided "Add Formal Verification" wizard (`sharplsp.verify.add`).
 * Lists F# projects first, probes installed verifiers while honoring Workspace Trust,
 * scaffolds starter proof files + `sharplsp.toml` `[verify]`, and opens the proof
 * beside the active editor. Implements [VERIFY-UI-WIZARD].
 */
import * as vscode from 'vscode';
import type { LanguageClient } from 'vscode-languageclient/node';
import { CMD_VERIFY_ADD, CONFIG_SECTION } from './constants.js';
import * as log from './log.js';
import { directoryOf, fileNameOf, fileStemOf, hasExtension, resolvePath } from './paths.js';
import { solutionProjects } from './solution.js';
import type { ExplorerNode } from './tree-nodes.js';
import { getErrorMessage } from './utils.js';
import {
  discoverWizardTargets,
  probeProviders,
  removeCreatedFiles,
  scaffoldVerification,
  type ToolProbeResult,
  type VerifyProviderId,
  type WizardTarget,
} from './verify-scaffold.js';
import type { App } from './app.js';

interface TargetPickItem extends vscode.QuickPickItem {
  readonly target: WizardTarget;
}

interface ProviderPickItem extends vscode.QuickPickItem {
  readonly providerId: VerifyProviderId;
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

/** Run the interactive Add Formal Verification wizard (F# first). */
export async function runAddVerificationWizard(
  app: App,
  contextNode?: ExplorerNode,
): Promise<string | undefined> {
  const target = await resolveWizardTarget(app, contextNode);
  if (target === undefined) return undefined;
  const selected = await pickProviders(target);
  if (selected === undefined || selected.length === 0) return undefined;
  return await applyWizardSelection(app, target, selected);
}

async function resolveWizardTarget(
  app: App,
  contextNode?: ExplorerNode,
): Promise<WizardTarget | undefined> {
  if (contextNode?.projectFilePath !== undefined) {
    return targetFromProjectPath(contextNode.projectFilePath);
  }
  const targets = collectWorkspaceTargets(app);
  if (targets.length === 0) {
    void vscode.window.showWarningMessage(
      'Open a workspace folder or .NET project before adding formal verification.',
    );
    return undefined;
  }
  const items: TargetPickItem[] = targets.map((target) => ({
    label: target.label,
    description: target.description,
    detail: target.directory,
    target,
  }));
  const picked = await vscode.window.showQuickPick(items, {
    title: 'Add Formal Verification (1/2) — Select Project',
    placeHolder: 'Choose an F# or C# project (or workspace root)',
  });
  return picked?.target;
}

function targetFromProjectPath(projectPath: string): WizardTarget {
  const absolute = resolvePath(projectPath);
  const kind = hasExtension(absolute, '.fsproj')
    ? 'fsharp'
    : hasExtension(absolute, '.csproj')
      ? 'csharp'
      : 'workspace';
  return {
    label: fileStemOf(absolute),
    description: fileNameOf(absolute),
    directory: directoryOf(absolute),
    projectPath: absolute,
    kind,
  };
}

function collectWorkspaceTargets(app: App): readonly WizardTarget[] {
  const projectPaths = solutionProjects(app);
  const roots = (vscode.workspace.workspaceFolders ?? []).map((folder) => folder.uri.fsPath);
  return discoverWizardTargets(projectPaths, roots);
}

async function pickProviders(
  target: WizardTarget,
): Promise<readonly VerifyProviderId[] | undefined> {
  const configured = configuredToolPaths();
  const probes = probeProviders(target.kind, configured, vscode.workspace.isTrusted);
  const items: ProviderPickItem[] = probes.map(toProviderPickItem);
  const picked = await vscode.window.showQuickPick(items, {
    title: `Add Formal Verification (2/2) — Verifiers for ${target.label}`,
    placeHolder: 'Select one or more verifiers to scaffold and enable in sharplsp.toml',
    canPickMany: true,
  });
  return picked?.map((item) => item.providerId);
}

function configuredToolPaths(): Readonly<Record<string, string>> {
  const verify = vscode.workspace.getConfiguration(`${CONFIG_SECTION}.verify`);
  return {
    muro: verify.get<string>('paths.muro') ?? '',
    lean: verify.get<string>('paths.lean') ?? '',
    lake: verify.get<string>('paths.lake') ?? '',
    leantesting: verify.get<string>('paths.leantesting') ?? '',
    leancil: verify.get<string>('paths.leancil') ?? '',
    sizzle: verify.get<string>('paths.sizzle') ?? '',
  };
}

function toProviderPickItem(probe: ToolProbeResult): ProviderPickItem {
  const status = probe.available
    ? '$(check) Installed'
    : `$(warning) Install: ${probe.descriptor.installHint}`;
  return {
    label: probe.descriptor.displayName,
    description: status,
    detail: probe.descriptor.summary,
    picked: probe.available && probe.descriptor.id === 'muro',
    providerId: probe.descriptor.id,
  };
}

/** Resolve the owning workspace folder for `target`, supporting multi-root workspaces. */
export function workspaceRootForTarget(target: WizardTarget): string {
  return (
    vscode.workspace.getWorkspaceFolder(vscode.Uri.file(target.directory))?.uri.fsPath ??
    vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ??
    target.directory
  );
}

async function applyWizardSelection(
  app: App,
  target: WizardTarget,
  selected: readonly VerifyProviderId[],
): Promise<string | undefined> {
  if (!vscode.workspace.isTrusted) {
    void vscode.window.showWarningMessage(
      'Trust this workspace before enabling formal verification in sharplsp.toml.',
    );
    return undefined;
  }
  const workspaceRoot = workspaceRootForTarget(target);
  const created: string[] = [];
  try {
    const lsp = app.client.value;
    if (lsp === undefined) throw new Error('the SharpLsp server is not running');
    const result = scaffoldVerification(target, selected);
    created.push(...result.createdFiles);
    await enableVerifiers(lsp, workspaceRoot, selected);
    return await finishWizardSelection(app, result, workspaceRoot, selected);
  } catch (error) {
    removeCreatedFiles(created);
    log.warn(app, `Add Formal Verification failed: ${getErrorMessage(error)}`);
    void vscode.window.showErrorMessage(
      `Add Formal Verification failed: ${getErrorMessage(error)}`,
    );
    return undefined;
  }
}

async function finishWizardSelection(
  app: App,
  result: ReturnType<typeof scaffoldVerification>,
  workspaceRoot: string,
  selected: readonly VerifyProviderId[],
): Promise<string> {
  if (result.primaryProofFile !== undefined) {
    await openProofBeside(result.primaryProofFile);
    await triggerVerifyIfAvailable(app, result.primaryProofFile);
  }
  const count = result.createdFiles.length;
  void vscode.window.showInformationMessage(
    `Configured formal verification (${selected.join(', ')}) in sharplsp.toml` +
      (count > 0 ? ` and created ${String(count)} starter proof file(s).` : '.'),
  );
  return result.primaryProofFile ?? workspaceRoot;
}

/** What the host wrote to `sharplsp.toml`. */
export interface EnabledVerifiers {
  readonly configPath: string;
  readonly verifiers: readonly string[];
}

/**
 * Enable `verifiers` in the workspace's `sharplsp.toml`. The host edits it as a TOML
 * document and refuses to write a configuration it would not load.
 */
export async function enableVerifiers(
  lsp: LanguageClient,
  workspaceRoot: string,
  verifiers: readonly VerifyProviderId[],
): Promise<EnabledVerifiers> {
  return await lsp.sendRequest<EnabledVerifiers>('sharplsp/verify/addVerifiers', {
    workspaceRoot,
    verifiers,
  });
}

async function openProofBeside(filePath: string): Promise<void> {
  const doc = await vscode.workspace.openTextDocument(vscode.Uri.file(filePath));
  await vscode.window.showTextDocument(doc, { viewColumn: vscode.ViewColumn.Beside });
}

async function triggerVerifyIfAvailable(app: App, filePath: string): Promise<void> {
  const verify = app.verifyUi.peek();
  if (verify === undefined) return;
  await verify.ui.verifyFile(filePath).catch((error: unknown) => {
    log.warn(app, `Initial proof verification skipped: ${getErrorMessage(error)}`);
  });
}
