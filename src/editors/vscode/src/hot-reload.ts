import * as vscode from 'vscode';
import { hotReloadOnSave } from './config.js';

import { info } from './log.js';
import { RAZOR_LANGUAGES } from './razor-html.js';
import { effect } from './signals.js';
import type { App } from './app.js';

/** Whether a hot reload session is currently active. */
export function isHotReloadRunning(app: App): boolean {
  return app.hotReloadRunning.peek();
}

/** Toggle hot reload on/off. */
function toggleHotReload(app: App): void {
  if (app.hotReloadRunning.peek()) {
    stopHotReload(app);
  } else {
    startHotReload(app);
  }
}

/** Start dotnet watch for hot reload. */
function startHotReload(app: App): void {
  if (app.hotReloadRunning.peek()) {
    void vscode.window.showWarningMessage('Hot Reload is already running.');
    return;
  }

  const folder = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ?? process.cwd();
  const terminal = vscode.window.createTerminal({ name: 'SharpLsp Hot Reload', cwd: folder });
  terminal.show();
  terminal.sendText('dotnet watch --non-interactive build');
  app.hotReloadTerminal.value = terminal;
  app.hotReloadRunning.value = true;
  info(app, 'Hot Reload started via dotnet watch');
}

/** Stop dotnet watch. */
function stopHotReload(app: App): void {
  const terminal = app.hotReloadTerminal.peek();
  if (terminal === undefined) {
    void vscode.window.showInformationMessage('Hot Reload is not running.');
    return;
  }

  app.hotReloadTerminal.value = undefined;
  app.hotReloadRunning.value = false;
  terminal.dispose();
  info(app, 'Hot Reload stopped');
}

/** Render the Hot Reload status bar item and context key from `hotReloadRunning`. */
function renderStatusBar(item: vscode.StatusBarItem, running: boolean): void {
  void vscode.commands.executeCommand('setContext', 'sharplsp.hotReloadRunning', running);
  item.text = running ? '$(flame) Hot Reload' : '$(circle-outline) Hot Reload';
  item.tooltip = running
    ? 'Hot Reload is active -- click to stop'
    : 'Hot Reload is stopped -- click to start';
  item.command = running ? 'sharplsp.hotReload.stop' : 'sharplsp.hotReload.start';
  item.color = running ? undefined : new vscode.ThemeColor('disabledForeground');
  item.show();
}

/** Handle save events: notify the watch terminal when onSave is enabled. */
function handleDocumentSave(app: App, doc: vscode.TextDocument): void {
  if (app.hotReloadTerminal.peek() === undefined) return;
  if (!hotReloadOnSave() || !isRelevantLanguage(doc.languageId)) return;
  info(app, `Hot Reload triggered on save: ${doc.uri.fsPath}`);
}

/** Check if the language is C#, F#, or Razor ([RAZOR-HOT-RELOAD]). */
export function isRelevantLanguage(languageId: string): boolean {
  return languageId === 'csharp' || languageId === 'fsharp' || RAZOR_LANGUAGES.includes(languageId);
}

/** Stop hot reload when a debug session ends. */
function handleDebugSessionEnd(app: App): void {
  if (app.hotReloadTerminal.peek() === undefined) return;
  info(app, 'Debug session ended -- stopping Hot Reload');
  stopHotReload(app);
}

/** Register hot reload commands and reactive status bar / lifecycle hooks. */
export function registerHotReloadCommands(app: App, context: vscode.ExtensionContext): void {
  app.hotReloadTerminal.value = undefined;
  app.hotReloadRunning.value = false;
  const statusBarItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  const stopRender = effect(() => {
    renderStatusBar(statusBarItem, app.hotReloadRunning.value);
  });

  context.subscriptions.push(
    new vscode.Disposable(stopRender),
    statusBarItem,
    vscode.commands.registerCommand('sharplsp.hotReload.start', () => {
      startHotReload(app);
    }),
    vscode.commands.registerCommand('sharplsp.hotReload.stop', () => {
      stopHotReload(app);
    }),
    vscode.commands.registerCommand('sharplsp.hotReload.toggle', () => {
      toggleHotReload(app);
    }),
    vscode.window.onDidCloseTerminal((closed) => {
      if (closed === app.hotReloadTerminal.peek()) {
        app.hotReloadTerminal.value = undefined;
        app.hotReloadRunning.value = false;
      }
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      handleDocumentSave(app, doc);
    }),
    vscode.debug.onDidTerminateDebugSession(() => {
      handleDebugSessionEnd(app);
    }),
  );
  info(app, 'Hot Reload commands registered');
}
