import * as vscode from 'vscode';
import { hotReloadOnSave } from './config.js';
import { hotReloadRunning, hotReloadTerminal } from './hot-reload-state.js';
import { info } from './log.js';
import { RAZOR_LANGUAGES } from './razor-html.js';
import { effect } from './signals.js';

/** Whether a hot reload session is currently active. */
export function isHotReloadRunning(): boolean {
  return hotReloadRunning.peek();
}

/** Toggle hot reload on/off. */
function toggleHotReload(): void {
  if (hotReloadRunning.peek()) {
    stopHotReload();
  } else {
    startHotReload();
  }
}

/** Start dotnet watch for hot reload. */
function startHotReload(): void {
  if (hotReloadRunning.peek()) {
    void vscode.window.showWarningMessage('Hot Reload is already running.');
    return;
  }

  const folder = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ?? process.cwd();
  const terminal = vscode.window.createTerminal({ name: 'SharpLsp Hot Reload', cwd: folder });
  terminal.show();
  terminal.sendText('dotnet watch --non-interactive build');
  hotReloadTerminal.value = terminal;
  hotReloadRunning.value = true;
  info('Hot Reload started via dotnet watch');
}

/** Stop dotnet watch. */
function stopHotReload(): void {
  const terminal = hotReloadTerminal.peek();
  if (terminal === undefined) {
    void vscode.window.showInformationMessage('Hot Reload is not running.');
    return;
  }

  hotReloadTerminal.value = undefined;
  hotReloadRunning.value = false;
  terminal.dispose();
  info('Hot Reload stopped');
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
function handleDocumentSave(doc: vscode.TextDocument): void {
  if (hotReloadTerminal.peek() === undefined) return;
  if (!hotReloadOnSave() || !isRelevantLanguage(doc.languageId)) return;
  info(`Hot Reload triggered on save: ${doc.uri.fsPath}`);
}

/** Check if the language is C#, F#, or Razor ([RAZOR-HOT-RELOAD]). */
export function isRelevantLanguage(languageId: string): boolean {
  return languageId === 'csharp' || languageId === 'fsharp' || RAZOR_LANGUAGES.includes(languageId);
}

/** Stop hot reload when a debug session ends. */
function handleDebugSessionEnd(): void {
  if (hotReloadTerminal.peek() === undefined) return;
  info('Debug session ended -- stopping Hot Reload');
  stopHotReload();
}

/** Register hot reload commands and reactive status bar / lifecycle hooks. */
export function registerHotReloadCommands(context: vscode.ExtensionContext): void {
  hotReloadTerminal.value = undefined;
  hotReloadRunning.value = false;
  const statusBarItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  const stopRender = effect(() => {
    renderStatusBar(statusBarItem, hotReloadRunning.value);
  });

  context.subscriptions.push(
    new vscode.Disposable(stopRender),
    statusBarItem,
    vscode.commands.registerCommand('sharplsp.hotReload.start', startHotReload),
    vscode.commands.registerCommand('sharplsp.hotReload.stop', stopHotReload),
    vscode.commands.registerCommand('sharplsp.hotReload.toggle', toggleHotReload),
    vscode.window.onDidCloseTerminal((closed) => {
      if (closed === hotReloadTerminal.peek()) {
        hotReloadTerminal.value = undefined;
        hotReloadRunning.value = false;
      }
    }),
    vscode.workspace.onDidSaveTextDocument(handleDocumentSave),
    vscode.debug.onDidTerminateDebugSession(handleDebugSessionEnd),
  );
  info('Hot Reload commands registered');
}
