/**
 * The active target framework of the focused document's project: a status-bar
 * item naming it, the `sharplsp.selectTargetFramework` pick that switches the
 * whole project, and a live view of both for the extension API. The server
 * owns the choice; this view re-reads it whenever the focused document changes,
 * the server announces a switch, or a read failed because the workspace was
 * still loading. Implements [NETFX-CONTEXT].
 */
import { fileStemOf } from './paths';
import * as vscode from 'vscode';
import type { LanguageClient } from 'vscode-languageclient/node';

import { CMD_SELECT_TARGET_FRAMEWORK } from './constants.js';
import * as log from './log.js';
import { effect } from './signals.js';
import { getErrorMessage, isRecord } from './utils.js';
import type { App } from './app.js';

/** The server's announcement that a project's framework changed. */
const CHANGED = 'sharplsp/targetFrameworkChanged';

/** Languages whose projects can target several frameworks. */
const LANGUAGES: ReadonlySet<string> = new Set(['csharp', 'fsharp']);

/** Delays between reads while the workspace has not loaded the document yet. */
const RETRY_MS = [500, 1000, 2000, 4000, 8000, 15000, 30000] as const;

/** What both `sharplsp/*TargetFramework` requests answer. */
export interface FrameworkContext {
  readonly active: string | undefined;
  readonly available: readonly string[];
  readonly project: string | undefined;
}

/** The framework context of the focused document. */
export interface ShownFramework extends FrameworkContext {
  readonly uri: vscode.Uri;
}

/** The context of a document whose project targets several frameworks. */
type MultiTargeted = ShownFramework & { readonly active: string };

/** What the extension wires: the API's live view, and the client hook-up. */
export interface TargetFrameworkUi {
  readonly status: TargetFrameworkStatus;
  /** Re-read on the server's announcement of a switch, and now the client is up. */
  readonly attach: (client: LanguageClient) => void;
  /** The framework context of `file`'s project, read from the server now. */
  readonly answerFor: (file: string) => Promise<FrameworkContext | undefined>;
}

/** The live view the extension API exposes. */
export interface TargetFrameworkStatus {
  readonly item: vscode.StatusBarItem;
  readonly visible: boolean;
  readonly active: string | undefined;
  readonly available: readonly string[];
}

/** Parse a reply; anything malformed reads as "nothing to choose between". */
function contextOf(reply: unknown): FrameworkContext {
  const record = isRecord(reply) ? reply : {};
  const available = Array.isArray(record.available) ? record.available : [];
  return {
    active: typeof record.active === 'string' ? record.active : undefined,
    available: available.filter((tfm): tfm is string => typeof tfm === 'string'),
    project: typeof record.project === 'string' ? record.project : undefined,
  };
}

/** A multi-targeted project shows the item; a single-target one hides it. */
function isVisible(shown: ShownFramework | undefined): shown is MultiTargeted {
  return shown?.active !== undefined && shown.available.length > 0;
}

/** Only the focused document can drive the status item. */
function visibleFramework(app: App): MultiTargeted | undefined {
  const shown = app.shownFramework.value;
  return isVisible(shown) && shown.uri.toString() === app.activeEditorUri.value ? shown : undefined;
}

/** The pick's rows: every framework, in declared order, the active one marked. */
function pickItems(shown: MultiTargeted): vscode.QuickPickItem[] {
  return shown.available.map((tfm) =>
    tfm === shown.active ? { label: tfm, description: 'active', picked: true } : { label: tfm },
  );
}

/** The project's display name: its file name without the extension. */
function projectName(shown: ShownFramework): string {
  return shown.project === undefined ? shown.uri.fsPath : fileStemOf(shown.project);
}

/** The focused document, when its language can be multi-targeted. */
function focusedDocument(): vscode.Uri | undefined {
  const document = vscode.window.activeTextEditor?.document;
  return document !== undefined && LANGUAGES.has(document.languageId) ? document.uri : undefined;
}

/** Cancel a retry and retire any outstanding response before the next read. */
function nextFrameworkRead(app: App): number {
  const previous = app.frameworkRead.peek();
  clearTimeout(previous.retry);
  const generation = previous.generation + 1;
  app.frameworkRead.value = { generation, retry: undefined };
  return generation;
}

/** Keeps the status view in step with the server. */
class FrameworkView {
  constructor(
    private readonly app: App,
    public readonly item: vscode.StatusBarItem,
    private readonly client: () => LanguageClient | undefined,
  ) {}

  public status(): TargetFrameworkStatus {
    const { app } = this;
    return {
      item: this.item,
      get visible() {
        return visibleFramework(app) !== undefined;
      },
      get active() {
        return visibleFramework(app)?.active;
      },
      get available() {
        return visibleFramework(app)?.available ?? [];
      },
    };
  }

  /** Render the item from the current context, whenever it changes. */
  public render(): () => void {
    return effect(() => {
      const shown = visibleFramework(this.app);
      if (shown === undefined) {
        this.item.hide();
        return;
      }
      this.item.text = `$(versions) ${shown.active}`;
      this.item.tooltip = `Target framework of ${projectName(shown)}: click to switch`;
      this.item.show();
    });
  }

  /** Re-read the focused document's context, retrying while the workspace loads. */
  public refresh(attempt = 0): void {
    const generation = nextFrameworkRead(this.app);
    const uri = focusedDocument();
    if (uri === undefined) {
      this.app.shownFramework.value = undefined;
      return;
    }
    void this.read(uri).then((context) => {
      if (generation !== this.app.frameworkRead.peek().generation) return;
      this.app.shownFramework.value = context === undefined ? undefined : { ...context, uri };
      // No project compiles it YET while the workspace loads: read again.
      const delay = RETRY_MS[attempt];
      if (context?.project === undefined && delay !== undefined) {
        const retry = setTimeout(() => {
          this.refresh(attempt + 1);
        }, delay);
        this.app.frameworkRead.value = { generation, retry };
      }
    });
  }

  /** Switch the focused document's project: to `tfm`, or to what the user picks. */
  public async select(tfm?: string): Promise<void> {
    const shown = await this.focused();
    if (!isVisible(shown)) {
      void vscode.window.showInformationMessage('This file belongs to a single-target project.');
      return;
    }
    const chosen = tfm ?? (await this.pick(shown));
    if (chosen === undefined) return;
    const switched = await this.send('sharplsp/setTargetFramework', shown.uri, chosen);
    if (
      switched !== undefined &&
      this.app.shownFramework.peek()?.uri.toString() === shown.uri.toString()
    ) {
      this.app.shownFramework.value = { ...switched, uri: shown.uri };
    }
  }

  /**
   * The focused document's context, read NOW: the item's last read may still
   * describe the editor focused before this one.
   */
  private async focused(): Promise<ShownFramework | undefined> {
    const { generation } = this.app.frameworkRead.peek();
    const uri = focusedDocument();
    const context = uri === undefined ? undefined : await this.read(uri);
    const shown = uri === undefined || context === undefined ? undefined : { ...context, uri };
    if (generation === this.app.frameworkRead.peek().generation)
      this.app.shownFramework.value = shown;
    return shown;
  }

  public dispose(): void {
    nextFrameworkRead(this.app);
    this.app.shownFramework.value = undefined;
  }

  private async pick(shown: MultiTargeted): Promise<string | undefined> {
    const placeHolder = `Target framework for ${projectName(shown)}`;
    return (await vscode.window.showQuickPick(pickItems(shown), { placeHolder }))?.label;
  }

  public async read(uri: vscode.Uri): Promise<FrameworkContext | undefined> {
    return await this.send('sharplsp/targetFramework', uri);
  }

  private async send(
    method: string,
    uri: vscode.Uri,
    targetFramework?: string,
  ): Promise<FrameworkContext | undefined> {
    const client = this.client();
    if (client?.isRunning() !== true) return undefined;
    const textDocument = { uri: client.code2ProtocolConverter.asUri(uri) };
    const params =
      targetFramework === undefined ? { textDocument } : { textDocument, targetFramework };
    try {
      return contextOf(await client.sendRequest(method, params));
    } catch (err: unknown) {
      log.traceInfo(this.app, `${method} ${uri.toString()}: ${getErrorMessage(err)}`);
      return undefined;
    }
  }
}

/**
 * Register the status item and the pick command, and return the live view the
 * extension API exposes plus the hook that wires the server's announcement.
 */
export function registerTargetFramework(
  app: App,
  context: vscode.ExtensionContext,
  client: () => LanguageClient | undefined,
): TargetFrameworkUi {
  const item = vscode.window.createStatusBarItem(
    'sharplsp.targetFramework',
    vscode.StatusBarAlignment.Right,
    100,
  );
  item.name = 'SharpLsp Target Framework';
  item.command = CMD_SELECT_TARGET_FRAMEWORK;
  const view = new FrameworkView(app, item, client);
  const stopRendering = view.render();
  const stopFocus = app.activeEditorUri.subscribe(() => {
    view.refresh();
  });
  context.subscriptions.push(
    { dispose: stopRendering },
    { dispose: stopFocus },
    item,
    view,
    vscode.commands.registerCommand(CMD_SELECT_TARGET_FRAMEWORK, async (tfm?: unknown) => {
      await view.select(typeof tfm === 'string' ? tfm : undefined);
    }),
  );
  const attach = (lsp: LanguageClient): void => {
    lsp.onNotification(CHANGED, () => {
      view.refresh();
    });
    view.refresh();
  };
  const answerFor = async (file: string): Promise<FrameworkContext | undefined> =>
    await view.read(vscode.Uri.file(file));
  return { status: view.status(), attach, answerFor };
}
