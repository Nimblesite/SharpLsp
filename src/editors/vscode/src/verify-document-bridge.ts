/**
 * Dynamic LSP bridge for non-.NET proof files advertised by the host's
 * `VerifierInfo`: forwards `didOpen`/`didChange`/`didSave`/`didClose` and
 * `codeLens`/`codeAction` requests without hardcoding any proof system.
 * Implements [VERIFY-ARCHITECTURE-LSP], [VERIFY-GENERIC-NO-IDS].
 */
import * as vscode from 'vscode';
import {
  CodeActionRequest,
  CodeLensRequest,
  type Middleware,
  type LanguageClient,
  State,
} from 'vscode-languageclient/node';
import type { verify } from '@nimblesite/lsp-profiler-ui';
import { proofDocumentFilters } from './proof-files.js';
import { effect } from './signals.js';
import { CMD_VERIFY_FILE, CMD_VERIFY_GENERATE_TESTS } from './constants.js';
import type { App } from './app.js';

/**
 * Forward lifecycle, CodeLens, and CodeActions for host-advertised proof files. Lenses are
 * asked for again whenever `report` changes: a check ends long after its file was opened.
 */
export function wireProofDocumentBridge(
  app: App,
  report: verify.VerifyStore['workspaceReport'],
): vscode.Disposable {
  const stop = effect(() => {
    const client = app.client.value;
    const filters = proofDocumentFilters(app.verifiers.value);
    if (client === undefined || filters.length === 0) return;
    const bridge = vscode.Disposable.from(...mountProofBridge(client, filters, report));
    return () => {
      bridge.dispose();
    };
  });
  return new vscode.Disposable(stop);
}

function mountProofBridge(
  client: LanguageClient,
  filters: readonly vscode.DocumentFilter[],
  report: verify.VerifyStore['workspaceReport'],
): readonly vscode.Disposable[] {
  const changed = new vscode.EventEmitter<void>();
  const stop = report.subscribe(() => {
    changed.fire();
  });
  const matches = (doc: vscode.TextDocument): boolean => vscode.languages.match(filters, doc) > 0;
  return [
    new vscode.Disposable(() => {
      stop();
      changed.dispose();
    }),
    ...forwardDocuments(client, matches),
    vscode.languages.registerCodeLensProvider(filters, {
      onDidChangeCodeLenses: changed.event,
      provideCodeLenses: async (doc, token) => await requestProofCodeLenses(client, doc, token),
    }),
    vscode.languages.registerCodeActionsProvider(filters, {
      provideCodeActions: async (doc, range, _ctx, token) =>
        await requestProofCodeActions(client, doc, range, token),
    }),
  ];
}

function forwardDocuments(
  client: LanguageClient,
  matches: (doc: vscode.TextDocument) => boolean,
): vscode.Disposable[] {
  const converter = client.code2ProtocolConverter;
  const open = (doc: vscode.TextDocument): void => {
    if (matches(doc))
      void client.sendNotification('textDocument/didOpen', converter.asOpenTextDocumentParams(doc));
  };
  for (const doc of vscode.workspace.textDocuments) open(doc);
  return [
    vscode.workspace.onDidOpenTextDocument(open),
    vscode.workspace.onDidChangeTextDocument(({ document, contentChanges }) => {
      if (contentChanges.length && matches(document))
        void client.sendNotification(
          'textDocument/didChange',
          converter.asChangeTextDocumentParams(document),
        );
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (matches(doc))
        void client.sendNotification(
          'textDocument/didSave',
          converter.asSaveTextDocumentParams(doc),
        );
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (matches(doc))
        void client.sendNotification(
          'textDocument/didClose',
          converter.asCloseTextDocumentParams(doc),
        );
    }),
  ];
}

async function requestProofCodeLenses(
  client: LanguageClient,
  doc: vscode.TextDocument,
  token: vscode.CancellationToken,
): Promise<vscode.CodeLens[]> {
  if (client.state !== State.Running) return [];
  const params = client.code2ProtocolConverter.asCodeLensParams(doc);
  const raw = await client.sendRequest(CodeLensRequest.type, params, token);
  const lenses = await client.protocol2CodeConverter.asCodeLenses(raw, token);
  return (lenses ?? []).map((lens) => remapLens(lens));
}

function remapLens(lens: vscode.CodeLens): vscode.CodeLens {
  const command = remapVerifyCommand(lens.command);
  return command === lens.command ? lens : new vscode.CodeLens(lens.range, command);
}

async function requestProofCodeActions(
  client: LanguageClient,
  doc: vscode.TextDocument,
  range: vscode.Range,
  token: vscode.CancellationToken,
): Promise<(vscode.CodeAction | vscode.Command)[]> {
  if (client.state !== State.Running) return [];
  const converter = client.code2ProtocolConverter;
  const raw = await client.sendRequest(
    CodeActionRequest.type,
    {
      textDocument: converter.asTextDocumentIdentifier(doc),
      range: converter.asRange(range),
      context: { diagnostics: [] },
    },
    token,
  );
  const actions = await client.protocol2CodeConverter.asCodeActionResult(raw ?? [], token);
  return actions.map((action) => remapVerifyAction(action));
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
      return lenses?.map((lens) => remapLens(lens));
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
