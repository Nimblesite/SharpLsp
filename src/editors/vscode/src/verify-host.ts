/**
 * Mounts `@nimblesite/lsp-profiler-ui`'s `verify` UI (Proof Explorer, reactive
 * `FileDecorationProvider` badges, gutter icons, and status bar) and registers
 * SharpLsp's `sharplsp.verify.*` commands.
 * Implements [VERIFY-UI-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS].
 */
import * as vscode from 'vscode';
import { type LanguageClient, type Middleware, State } from 'vscode-languageclient/node';
import { verify } from '@nimblesite/lsp-profiler-ui';
import {
  CMD_VERIFY_DETECT_TOOLS,
  CMD_VERIFY_FILE,
  CMD_VERIFY_GENERATE_TESTS,
  CMD_VERIFY_WORKSPACE,
  VIEW_VERIFY_EXPLORER,
} from './constants.js';
import * as log from './log.js';
import { hasExtension } from './paths.js';
import { solutionProjects } from './solution.js';
import { ExplorerNode } from './tree-nodes.js';
import { getErrorMessage } from './utils.js';
import type { App } from './app.js';

type ReportListener = (report: verify.Wire.VerificationWorkspaceReport) => void;

/** Mounted verification UI handle and language-client seam. */
export interface SharpLspVerifyUi {
  readonly ui: verify.VerifyUi;
  /** Attach a running language client or detach on stop/restart. */
  setClient(client: LanguageClient | undefined): void;
}

/** Register Proof Explorer, live badges, gutter icons, status bar, and verify commands. */
export function registerVerify(app: App, context: vscode.ExtensionContext): SharpLspVerifyUi {
  const listeners = new Set<ReportListener>();
  let clientSubs: vscode.Disposable | undefined;
  const host = createVerifyHost(app, listeners);
  const ui = verify.registerVerifyUi(context, host, {
    viewId: VIEW_VERIFY_EXPLORER,
    statusCommand: `${VIEW_VERIFY_EXPLORER}.focus`,
  });
  registerVerifyCommands(app, context, host, ui);
  context.subscriptions.push({
    dispose: (): void => {
      clientSubs?.dispose();
      clientSubs = undefined;
      listeners.clear();
    },
  });
  return {
    ui,
    setClient(next): void {
      clientSubs?.dispose();
      clientSubs = undefined;
      if (next === undefined) {
        ui.store.reset();
        return;
      }
      clientSubs = vscode.Disposable.from(
        next.onNotification(
          verify.METHODS.STATE_CHANGED,
          (report: verify.Wire.VerificationWorkspaceReport) => {
            for (const listener of listeners) listener(report);
          },
        ),
        next.onDidChangeState((event) => {
          if (event.newState === State.Stopped) ui.store.reset();
        }),
      );
    },
  };
}

function createVerifyHost(app: App, listeners: Set<ReportListener>): verify.VerifyHost {
  return {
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
      await runSafe(app, 'Verify Workspace', async () => {
        await ui.verifyWorkspace();
      });
    }),
    vscode.commands.registerCommand(CMD_VERIFY_GENERATE_TESTS, async (target?: unknown) => {
      await runGenerateTests(app, host, target);
    }),
    vscode.commands.registerCommand(CMD_VERIFY_DETECT_TOOLS, async () => {
      await runDetectTools(app, host);
    }),
  );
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

async function runGenerateTests(app: App, host: verify.VerifyHost, target: unknown): Promise<void> {
  const filePath = resolveTargetFile(target);
  if (filePath === undefined || !hasExtension(filePath, '.muro')) {
    void vscode.window.showInformationMessage('Open or select a .muro book to generate tests.');
    return;
  }
  const targetLanguage = resolveTargetLanguage(target) ?? preferredTargetLanguage(app);
  const params: verify.Wire.GenerateTestsParams = {
    file_path: filePath,
    target_language: targetLanguage,
  };
  await runSafe(app, 'Generate Tests from Proof', async () => {
    await host.executeCommand('sharplsp.lspVerify.generateTests', params);
    const label =
      targetLanguage.kind === 'FSharp'
        ? 'F# xUnit tests'
        : targetLanguage.kind === 'CSharp'
          ? 'C# xUnit tests'
          : 'proof artifacts';
    void vscode.window.showInformationMessage(`Generated ${label} from proof.`);
  });
}

async function runDetectTools(app: App, host: verify.VerifyHost): Promise<void> {
  await runSafe(app, 'Detect Verification Tools', async () => {
    const raw = await host.executeCommand('sharplsp.lspVerify.detectTools', {});
    const summary = formatDetectedTools(raw);
    log.info(app, `Verification tools: ${summary}`);
    void vscode.window.showInformationMessage(`Formal verification tools: ${summary}`);
  });
}

const VERIFY_COMMAND_MAP: Readonly<Record<string, string>> = {
  'sharplsp.lspVerify.verifyFile': CMD_VERIFY_FILE,
  'sharplsp.lspVerify.generateTests': CMD_VERIFY_GENERATE_TESTS,
};

/**
 * Remap server-emitted `sharplsp.lspVerify.*` CodeLens/CodeAction commands onto
 * SharpLsp's contributed VS Code commands (`SharpLspClient` disables the stock
 * `executeCommand` feature). Implements [VERIFY-ARCHITECTURE-LSP].
 */
export function remapVerifyCommand(
  command: vscode.Command | undefined,
): vscode.Command | undefined {
  if (command === undefined) return undefined;
  const mapped = VERIFY_COMMAND_MAP[command.command];
  return mapped === undefined ? command : { ...command, command: mapped };
}

/** Middleware routing server-emitted verify CodeLens & CodeAction clicks to VS Code commands. */
export function createVerifyCommandMiddleware(): Pick<
  Middleware,
  'provideCodeLenses' | 'provideCodeActions'
> {
  return {
    async provideCodeLenses(document, token, next) {
      const lenses = await next(document, token);
      return lenses?.map((lens) => {
        const remapped = remapVerifyCommand(lens.command);
        return remapped === lens.command ? lens : new vscode.CodeLens(lens.range, remapped);
      });
    },
    async provideCodeActions(document, range, context, token, next) {
      const actions = await next(document, range, context, token);
      return actions?.map((item) => remapVerifyAction(item));
    },
  };
}

function remapVerifyAction(
  item: vscode.Command | vscode.CodeAction,
): vscode.Command | vscode.CodeAction {
  if (item instanceof vscode.CodeAction) {
    const remapped = remapVerifyCommand(item.command);
    if (remapped !== undefined && remapped !== item.command) item.command = remapped;
    return item;
  }
  return remapVerifyCommand(item) ?? item;
}

function resolveTargetFile(target: unknown): string | undefined {
  if (typeof target === 'string' && target.trim() !== '') return target;
  if (target instanceof vscode.Uri) return target.fsPath;
  if (target instanceof ExplorerNode && target.resourceUri !== undefined) {
    return target.resourceUri.fsPath;
  }
  if (
    typeof target === 'object' &&
    target !== null &&
    'file_path' in target &&
    typeof target.file_path === 'string' &&
    target.file_path.trim() !== ''
  ) {
    return target.file_path;
  }
  return vscode.window.activeTextEditor?.document.uri.fsPath;
}

/** Read an explicit `target_language` from CodeAction command args without prompting. */
export function resolveTargetLanguage(target: unknown): verify.Wire.TargetLanguage | undefined {
  if (typeof target !== 'object' || target === null || !('target_language' in target)) {
    return undefined;
  }
  const lang = target.target_language;
  if (typeof lang !== 'object' || lang === null || !('kind' in lang)) return undefined;
  if (lang.kind === 'FSharp' || lang.kind === 'CSharp' || lang.kind === 'Proof') {
    return { kind: lang.kind };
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

function formatDetectedTools(raw: unknown): string {
  if (typeof raw !== 'object' || raw === null || !('tools' in raw) || !Array.isArray(raw.tools)) {
    return 'none reported';
  }
  const parts = raw.tools.map((entry: unknown) => {
    if (typeof entry !== 'object' || entry === null) return '';
    const id =
      'verifier_id' in entry && typeof entry.verifier_id === 'string' ? entry.verifier_id : '';
    const ok = 'available' in entry && entry.available === true;
    return id === '' ? '' : `${id}: ${ok ? 'installed' : 'missing'}`;
  });
  const valid = parts.filter((item) => item !== '');
  return valid.length > 0 ? valid.join(', ') : 'none reported';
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
