/**
 * Mounts `@nimblesite/lsp-profiler-ui`'s `verify` UI (code-first Proof Explorer,
 * reactive `FileDecorationProvider` badges, gutter icons, and status bar),
 * registers SharpLsp's `sharplsp.verify.*` commands, drives capability-based
 * context keys, and delegates proof document lifecycle to `verify-document-bridge`.
 * Implements [VERIFY-UI-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS],
 * [VERIFY-GENERIC-NO-IDS], [VERIFY-GENERIC-CAPABILITIES], [VERIFY-GENERIC-CODE].
 */
import * as vscode from 'vscode';
import { type LanguageClient, State } from 'vscode-languageclient/node';
import { verify } from '@nimblesite/lsp-profiler-ui';
import {
  CMD_VERIFY_FILE,
  CMD_VERIFY_GENERATE_TESTS,
  CMD_VERIFY_OPEN_PROOF,
  CMD_VERIFY_WORKSPACE,
  CONTEXT_VERIFY_CAN_GENERATE_TESTS,
  CONTEXT_VERIFY_CAN_VERIFY,
  CONTEXT_VERIFY_HAS_PROOFS,
  VIEW_VERIFY_EXPLORER,
} from './constants.js';
import * as log from './log.js';
import { filePathFromUri, fileStemOf, hasExtension } from './paths.js';
import {
  fetchVerifierCapabilities,
  openProof,
  owningProjectOf,
  verifierMatchesFile,
} from './proof-files.js';
import { effect } from './signals.js';
import { solutionProjects } from './solution.js';
import { ExplorerNode } from './tree-nodes.js';
import { getErrorMessage, isRecord } from './utils.js';
import { wireProofDocumentBridge } from './verify-document-bridge.js';
import type { App } from './app.js';

type ReportListener = (report: verify.Wire.VerificationWorkspaceReport) => void;

/** Mounted verification UI handle. */
export interface SharpLspVerifyUi {
  readonly ui: verify.VerifyUi;
}

/** Active editor verification capabilities derived strictly from host `VerifierInfo`. */
export interface ActiveVerifyActions {
  readonly canVerify: boolean;
  readonly canGenerateTests: boolean;
}

/** Compute editor verification actions strictly from host-advertised `VerifierInfo`. */
export function activeVerifyActions(
  filePath: string | undefined,
  verifiers: readonly verify.Wire.VerifierInfo[],
): ActiveVerifyActions {
  if (filePath === undefined || filePath.trim() === '') {
    return { canVerify: false, canGenerateTests: false };
  }
  const matching = verifiers.filter((entry) => verifierMatchesFile(entry, filePath));
  return {
    canVerify: matching.some((entry) => entry.capabilities.batch_check),
    canGenerateTests: matching.some((entry) => entry.capabilities.code_generation),
  };
}

/** Resolve the owning C#/F# project display name for `filePath` in the loaded solution. */
export function projectNameForFile(app: App, filePath: string): string | undefined {
  const owner = owningProjectOf(filePath, solutionProjects(app));
  return owner === undefined ? undefined : fileStemOf(owner);
}

/** Register Proof Explorer, live badges, gutter icons, status bar, and verify commands. */
export function registerVerify(app: App, context: vscode.ExtensionContext): SharpLspVerifyUi {
  const listeners = new Set<ReportListener>();
  const host = createVerifyHost(app, listeners);
  const ui = verify.registerVerifyUi(context, host, {
    viewId: VIEW_VERIFY_EXPLORER,
    statusCommand: `${VIEW_VERIFY_EXPLORER}.focus`,
  });
  registerVerifyCommands(app, context, host, ui);
  const stop = effect(() => {
    const client = app.client.value;
    if (client === undefined) return;
    const connection = attachVerifyClient(app, client, ui, listeners);
    return () => {
      connection.dispose();
      app.verifiers.value = [];
      ui.store.reset();
    };
  });
  context.subscriptions.push(
    wireVerifyContextKeys(app),
    wireProofDocumentBridge(app, ui.store.workspaceReport),
    new vscode.Disposable(stop),
    new vscode.Disposable(() => {
      listeners.clear();
    }),
  );
  return { ui };
}

function attachVerifyClient(
  app: App,
  client: LanguageClient,
  ui: verify.VerifyUi,
  listeners: Set<ReportListener>,
): { dispose(): void } {
  const loadCaps = (): void => {
    void fetchVerifierCapabilities(app, client).catch((error: unknown) => {
      log.warn(app, `Failed to load verifier capabilities: ${getErrorMessage(error)}`);
    });
  };
  const onState = client.onNotification(
    verify.METHODS.STATE_CHANGED,
    (report: verify.Wire.VerificationWorkspaceReport) => {
      for (const listener of listeners) listener(report);
    },
  );
  const onLifecycle = client.onDidChangeState((event) => {
    if (event.newState === State.Running) loadCaps();
    if (event.newState === State.Stopped) {
      app.verifiers.value = [];
      ui.store.reset();
    }
  });
  if (client.state === State.Running) loadCaps();
  return {
    dispose: (): void => {
      onState.dispose();
      onLifecycle.dispose();
    },
  };
}

function createVerifyHost(app: App, listeners: Set<ReportListener>): verify.VerifyHost {
  return {
    projectOf: (filePath): string | undefined => projectNameForFile(app, filePath),
    verifiers: app.verifiers,
    commandPrefix: 'sharplsp',
    executeCommand: async (command, params): Promise<unknown> => {
      const lsp = app.client.peek();
      if (lsp === undefined) throw new Error('the SharpLsp server is not running');
      return await lsp.sendRequest('workspace/executeCommand', {
        command,
        arguments: [params],
      });
    },
    onStateChanged: (listener): vscode.Disposable => {
      listeners.add(listener);
      return new vscode.Disposable(() => {
        listeners.delete(listener);
      });
    },
  };
}

function registerVerifyCommands(
  app: App,
  context: vscode.ExtensionContext,
  host: verify.VerifyHost,
  ui: verify.VerifyUi,
): void {
  context.subscriptions.push(
    vscode.commands.registerCommand(CMD_VERIFY_FILE, async (target?: unknown) => {
      await runVerifyFile(app, ui, target);
    }),
    vscode.commands.registerCommand(CMD_VERIFY_WORKSPACE, async () => {
      await runSafe(app, 'Verify All', async () => {
        await ui.verifyWorkspace();
      });
    }),
    vscode.commands.registerCommand(CMD_VERIFY_GENERATE_TESTS, async (target?: unknown) => {
      await runGenerateTests(app, host, target);
    }),
    vscode.commands.registerCommand(CMD_VERIFY_OPEN_PROOF, async (target?: unknown) => {
      await runOpenProof(app, target);
    }),
  );
}

/** Sync `sharplsp.verify.canVerify` and `sharplsp.verify.canGenerateTests` reactively. */
function wireVerifyContextKeys(app: App): vscode.Disposable {
  const publish = (
    activeUri: string | undefined,
    verifiers: readonly verify.Wire.VerifierInfo[],
  ): void => {
    const editorUri = vscode.window.activeTextEditor?.document.uri;
    const filePath =
      editorUri?.scheme === 'file'
        ? editorUri.fsPath
        : activeUri?.startsWith('file:') === true
          ? filePathFromUri(activeUri)
          : undefined;
    const actions = activeVerifyActions(filePath, verifiers);
    void vscode.commands.executeCommand('setContext', CONTEXT_VERIFY_CAN_VERIFY, actions.canVerify);
    void vscode.commands.executeCommand(
      'setContext',
      CONTEXT_VERIFY_CAN_GENERATE_TESTS,
      actions.canGenerateTests,
    );
  };
  const stopEffect = effect(() => {
    publish(app.activeEditorUri.value, app.verifiers.value);
  });
  const stopProofs = effect(() => {
    const hasProofs = app.proofFiles.value.length > 0;
    void vscode.commands.executeCommand('setContext', CONTEXT_VERIFY_HAS_PROOFS, hasProofs);
  });
  const onEditor = vscode.window.onDidChangeActiveTextEditor(() => {
    publish(app.activeEditorUri.peek(), app.verifiers.peek());
  });
  return new vscode.Disposable(() => {
    stopEffect();
    stopProofs();
    onEditor.dispose();
  });
}

async function runOpenProof(app: App, target: unknown): Promise<void> {
  const filePath = resolveTargetFile(target);
  if (filePath === undefined) return;
  const rawLine =
    isRecord(target) && typeof target.line === 'number' && Number.isFinite(target.line)
      ? Math.max(0, Math.trunc(target.line))
      : 0;
  await runSafe(app, 'Open Linked Proof', async () => {
    await openProof(app, filePath, rawLine);
  });
}

async function runVerifyFile(app: App, ui: verify.VerifyUi, target: unknown): Promise<void> {
  const filePath = resolveTargetFile(target);
  if (filePath === undefined) {
    void vscode.window.showInformationMessage('Open or select a proof file to verify.');
    return;
  }
  await runSafe(app, 'Verify File', async () => {
    await ui.verifyFile(filePath);
  });
}

async function ensureVerifiers(app: App): Promise<readonly verify.Wire.VerifierInfo[]> {
  const cached = app.verifiers.peek();
  if (cached.length > 0) return cached;
  const lsp = app.client.peek();
  if (lsp === undefined) return [];
  return await fetchVerifierCapabilities(app, lsp);
}

async function runGenerateTests(app: App, host: verify.VerifyHost, target: unknown): Promise<void> {
  const filePath = resolveTargetFile(target);
  const verifiers = await ensureVerifiers(app);
  if (filePath === undefined || !activeVerifyActions(filePath, verifiers).canGenerateTests) {
    void vscode.window.showInformationMessage(
      'Open or select a proof file whose verifier supports test generation.',
    );
    return;
  }
  const targetLanguage = resolveTargetLanguage(target) ?? preferredTargetLanguage(app);
  const params: verify.Wire.GenerateTestsParams = {
    file_path: filePath,
    target_language: targetLanguage,
  };
  await runSafe(app, 'Generate Tests from Proof', async () => {
    const report = await host.executeCommand('sharplsp.lspVerify.generateTests', params);
    const label =
      targetLanguage.kind === 'FSharp'
        ? 'F# tests'
        : targetLanguage.kind === 'CSharp'
          ? 'C# tests'
          : 'proof artifacts';
    void vscode.window.showInformationMessage(
      `Generated ${label} from proof${generatedFile(report)}.`,
    );
  });
}

/** Where the host wrote the tests, for the success message ([VERIFY-UI-GENERATE-TESTS]). */
export function generatedFile(report: unknown): string {
  const artifacts: unknown = isRecord(report) ? report.artifacts : undefined;
  const first: unknown = Array.isArray(artifacts) ? artifacts[0] : undefined;
  return isRecord(first) && typeof first.file_path === 'string'
    ? `: ${vscode.workspace.asRelativePath(first.file_path)}`
    : '';
}

function resolveTargetFile(target: unknown): string | undefined {
  if (typeof target === 'string' && target.trim() !== '') return target;
  if (target instanceof vscode.Uri) return target.fsPath;
  if (target instanceof ExplorerNode && target.resourceUri !== undefined) {
    return target.resourceUri.fsPath;
  }
  if (isRecord(target) && typeof target.file_path === 'string' && target.file_path.trim() !== '') {
    return target.file_path;
  }
  return vscode.window.activeTextEditor?.document.uri.fsPath;
}

/** Read an explicit `target_language` from CodeAction command args without prompting. */
export function resolveTargetLanguage(target: unknown): verify.Wire.TargetLanguage | undefined {
  if (!isRecord(target) || !isRecord(target.target_language)) return undefined;
  const { kind } = target.target_language;
  if (kind === 'FSharp' || kind === 'CSharp' || kind === 'Proof') {
    return { kind };
  }
  return undefined;
}

/** Prefer F# test generation unless the loaded solution contains only C# projects. */
function preferredTargetLanguage(app: App): verify.Wire.TargetLanguage {
  const projects = solutionProjects(app);
  const hasFSharp = projects.some((file) => hasExtension(file, '.fsproj'));
  const hasCSharp = projects.some((file) => hasExtension(file, '.csproj'));
  return !hasFSharp && hasCSharp ? { kind: 'CSharp' } : { kind: 'FSharp' };
}

async function runSafe(app: App, label: string, action: () => Promise<void>): Promise<void> {
  try {
    await action();
  } catch (error) {
    const message = getErrorMessage(error);
    log.warn(app, `${label} failed: ${message}`);
    void vscode.window.showErrorMessage(`${label} failed: ${message}`);
  }
}
