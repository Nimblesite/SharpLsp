/**
 * Mounts `@nimblesite/lsp-profiler-ui`'s `verify` UI (Proof Explorer, reactive
 * `FileDecorationProvider` badges, gutter icons, and status bar), registers
 * SharpLsp's `sharplsp.verify.*` commands, drives capability-based context keys,
 * and bridges proof document lifecycle + CodeLens/CodeAction requests from the
 * host's `VerifierInfo` with zero hardcoded proof systems.
 * Implements [VERIFY-UI-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS],
 * [VERIFY-GENERIC-NO-IDS], [VERIFY-GENERIC-CAPABILITIES].
 */
import * as vscode from 'vscode';
import { type LanguageClient, type Middleware, State } from 'vscode-languageclient/node';
import { verify } from '@nimblesite/lsp-profiler-ui';
import {
  CMD_VERIFY_FILE,
  CMD_VERIFY_GENERATE_TESTS,
  CMD_VERIFY_OPEN_PROOF,
  CMD_VERIFY_WORKSPACE,
  CONTEXT_VERIFY_CAN_GENERATE_TESTS,
  CONTEXT_VERIFY_CAN_VERIFY,
  VIEW_VERIFY_EXPLORER,
} from './constants.js';
import * as log from './log.js';
import { hasExtension } from './paths.js';
import {
  fetchVerifierCapabilities,
  proofDocumentFilters,
  verifierMatchesFile,
} from './proof-files.js';
import { effect } from './signals.js';
import { solutionProjects } from './solution.js';
import { ExplorerNode } from './tree-nodes.js';
import { getErrorMessage, isRecord } from './utils.js';
import type { App } from './app.js';

type ReportListener = (report: verify.Wire.VerificationWorkspaceReport) => void;

/** Mounted verification UI handle and language-client seam. */
export interface SharpLspVerifyUi {
  readonly ui: verify.VerifyUi;
  /** Attach a running language client or detach on stop/restart. */
  setClient(client: LanguageClient | undefined): void;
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
  const matching = verifiers.filter(
    (entry) => entry.capabilities.batch_check && verifierMatchesFile(entry, filePath),
  );
  return {
    canVerify: matching.length > 0,
    canGenerateTests: matching.some((entry) => entry.capabilities.code_generation),
  };
}

/** Register Proof Explorer, live badges, gutter icons, status bar, and verify commands. */
export function registerVerify(app: App, context: vscode.ExtensionContext): SharpLspVerifyUi {
  const listeners = new Set<ReportListener>();
  let clientSubs: { dispose(): void } | undefined;
  const host = createVerifyHost(app, listeners);
  const ui = verify.registerVerifyUi(context, host, {
    viewId: VIEW_VERIFY_EXPLORER,
    statusCommand: `${VIEW_VERIFY_EXPLORER}.focus`,
  });
  registerVerifyCommands(app, context, host, ui);
  context.subscriptions.push(
    wireVerifyContextKeys(app),
    wireProofDocumentBridge(app),
    new vscode.Disposable(() => {
      clientSubs?.dispose();
      clientSubs = undefined;
      listeners.clear();
    }),
  );
  return {
    ui,
    setClient(next): void {
      clientSubs?.dispose();
      clientSubs = undefined;
      if (next === undefined) {
        app.verifiers.value = [];
        ui.store.reset();
        return;
      }
      clientSubs = attachVerifyClient(app, next, ui, listeners);
    },
  };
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
          ? vscode.Uri.parse(activeUri).fsPath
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
  const onEditor = vscode.window.onDidChangeActiveTextEditor(() => {
    publish(app.activeEditorUri.peek(), app.verifiers.peek());
  });
  return new vscode.Disposable(() => {
    stopEffect();
    onEditor.dispose();
  });
}

/** Forward lifecycle, CodeLens, and CodeActions for host-advertised proof files. */
function wireProofDocumentBridge(app: App): vscode.Disposable {
  let subs: readonly { dispose(): void }[] = [];
  const disposeSubs = (): void => {
    for (const sub of subs) sub.dispose();
    subs = [];
  };
  const stopEffect = effect(() => {
    disposeSubs();
    const client = app.client.value;
    const filters = proofDocumentFilters(app.verifiers.value);
    if (client === undefined || filters.length === 0) return;
    subs = mountProofBridge(client, filters);
  });
  return new vscode.Disposable(() => {
    stopEffect();
    disposeSubs();
  });
}

function mountProofBridge(
  client: LanguageClient,
  filters: readonly vscode.DocumentFilter[],
): readonly { dispose(): void }[] {
  const matches = (doc: vscode.TextDocument): boolean => vscode.languages.match(filters, doc) > 0;
  for (const doc of vscode.workspace.textDocuments) {
    if (matches(doc)) sendProofDidOpen(client, doc);
  }
  return [
    vscode.workspace.onDidOpenTextDocument((doc) => {
      if (matches(doc)) sendProofDidOpen(client, doc);
    }),
    vscode.workspace.onDidChangeTextDocument((event) => {
      if (event.contentChanges.length > 0 && matches(event.document)) {
        sendProofDidChange(client, event.document);
      }
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (matches(doc)) {
        void client.sendNotification('textDocument/didSave', {
          textDocument: { uri: doc.uri.toString() },
        });
      }
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (matches(doc)) {
        void client.sendNotification('textDocument/didClose', {
          textDocument: { uri: doc.uri.toString() },
        });
      }
    }),
    vscode.languages.registerCodeLensProvider(filters, {
      provideCodeLenses: async (doc, token) => await requestProofCodeLenses(client, doc, token),
    }),
    vscode.languages.registerCodeActionsProvider(filters, {
      provideCodeActions: async (doc, range, _ctx, token) =>
        await requestProofCodeActions(client, doc, range, token),
    }),
  ];
}

function sendProofDidOpen(client: LanguageClient, doc: vscode.TextDocument): void {
  void client.sendNotification('textDocument/didOpen', {
    textDocument: {
      uri: doc.uri.toString(),
      languageId: doc.languageId,
      version: doc.version,
      text: doc.getText(),
    },
  });
}

function sendProofDidChange(client: LanguageClient, doc: vscode.TextDocument): void {
  void client.sendNotification('textDocument/didChange', {
    textDocument: { uri: doc.uri.toString(), version: doc.version },
    contentChanges: [{ text: doc.getText() }],
  });
}

async function requestProofCodeLenses(
  client: LanguageClient,
  doc: vscode.TextDocument,
  token: vscode.CancellationToken,
): Promise<vscode.CodeLens[]> {
  if (client.state !== State.Running) return [];
  const raw: unknown = await client.sendRequest(
    'textDocument/codeLens',
    { textDocument: { uri: doc.uri.toString() } },
    token,
  );
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((entry: unknown) => {
    const lens = parseLspCodeLens(entry);
    return lens === undefined ? [] : [lens];
  });
}

async function requestProofCodeActions(
  client: LanguageClient,
  doc: vscode.TextDocument,
  range: vscode.Range,
  token: vscode.CancellationToken,
): Promise<vscode.CodeAction[]> {
  if (client.state !== State.Running) return [];
  const raw: unknown = await client.sendRequest(
    'textDocument/codeAction',
    {
      textDocument: { uri: doc.uri.toString() },
      range: {
        start: { line: range.start.line, character: range.start.character },
        end: { line: range.end.line, character: range.end.character },
      },
      context: { diagnostics: [] },
    },
    token,
  );
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((entry: unknown) => {
    const action = parseLspCodeAction(entry);
    return action === undefined ? [] : [action];
  });
}

function parseLspRange(raw: unknown): vscode.Range | undefined {
  if (!isRecord(raw) || !isRecord(raw.start) || !isRecord(raw.end)) return undefined;
  const sLine = raw.start.line;
  const sChar = raw.start.character;
  const eLine = raw.end.line;
  const eChar = raw.end.character;
  if (
    typeof sLine !== 'number' ||
    typeof sChar !== 'number' ||
    typeof eLine !== 'number' ||
    typeof eChar !== 'number'
  ) {
    return undefined;
  }
  return new vscode.Range(sLine, sChar, eLine, eChar);
}

function parseLspCommand(raw: unknown): vscode.Command | undefined {
  if (!isRecord(raw) || typeof raw.title !== 'string' || typeof raw.command !== 'string') {
    return undefined;
  }
  const args = Array.isArray(raw.arguments) ? raw.arguments : undefined;
  return remapVerifyCommand({
    title: raw.title,
    command: raw.command,
    ...(args !== undefined ? { arguments: args } : {}),
  });
}

function parseLspCodeLens(raw: unknown): vscode.CodeLens | undefined {
  if (!isRecord(raw)) return undefined;
  const range = parseLspRange(raw.range);
  if (range === undefined) return undefined;
  return new vscode.CodeLens(range, parseLspCommand(raw.command));
}

function parseLspCodeAction(raw: unknown): vscode.CodeAction | undefined {
  if (!isRecord(raw) || typeof raw.title !== 'string') return undefined;
  const kind =
    typeof raw.kind === 'string' && raw.kind !== ''
      ? vscode.CodeActionKind.Empty.append(raw.kind)
      : undefined;
  const action = new vscode.CodeAction(raw.title, kind);
  const command = parseLspCommand(raw.command);
  if (command !== undefined) action.command = command;
  return action;
}

async function runOpenProof(app: App, target: unknown): Promise<void> {
  const filePath = resolveTargetFile(target);
  if (filePath === undefined) return;
  const rawLine =
    isRecord(target) && typeof target.line === 'number' && Number.isFinite(target.line)
      ? Math.max(0, Math.trunc(target.line))
      : 0;
  await runSafe(app, 'Open Linked Proof', async () => {
    const doc = await vscode.workspace.openTextDocument(vscode.Uri.file(filePath));
    const line = Math.min(rawLine, Math.max(0, doc.lineCount - 1));
    const pos = new vscode.Position(line, 0);
    await vscode.window.showTextDocument(doc, {
      viewColumn: vscode.ViewColumn.Beside,
      selection: new vscode.Range(pos, pos),
    });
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
