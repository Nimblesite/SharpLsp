import {
  type Disposable,
  StatusBarAlignment,
  type StatusBarItem,
  ThemeColor,
  window,
} from 'vscode';
import { EXTENSION_NAME, CMD_RESTART_SERVER } from './constants.js';
import { summarizeLoadProgress } from './load-progress.js';
import { effect } from './signals.js';
import { ServerState } from './state.js';
import type { App } from './app.js';

export { ServerState };

const ICONS: Readonly<Record<ServerState, string>> = {
  [ServerState.Starting]: '$(loading~spin)',
  [ServerState.Running]: '$(flame)',
  [ServerState.Stopped]: '$(circle-outline)',
  [ServerState.Error]: '$(error)',
};

const TOOLTIPS: Readonly<Record<ServerState, string>> = {
  [ServerState.Starting]: `${EXTENSION_NAME}: Starting…`,
  [ServerState.Running]: `${EXTENSION_NAME}: Running — click to restart`,
  [ServerState.Stopped]: `${EXTENSION_NAME}: Stopped`,
  [ServerState.Error]: `${EXTENSION_NAME}: Error — click to restart`,
};

const COLORS: Readonly<Record<ServerState, ThemeColor | undefined>> = {
  [ServerState.Starting]: new ThemeColor('statusBarItem.warningForeground'),
  [ServerState.Running]: undefined,
  [ServerState.Stopped]: new ThemeColor('disabledForeground'),
  [ServerState.Error]: new ThemeColor('statusBarItem.errorForeground'),
};

/**
 * Pure reactive projection of centralized `serverState`, `loadPhase`, and
 * `loadProgress` signals ([VSCODE-REACTIVITY-STATE], [SE-LOADING-FEEDBACK]).
 */
export class SharpLspStatusBar implements Disposable {
  private readonly item: StatusBarItem;
  private readonly stopEffect: () => void;
  private disposed = false;

  constructor(private readonly app: App) {
    this.item = window.createStatusBarItem(StatusBarAlignment.Left, 100);
    this.item.command = CMD_RESTART_SERVER;
    this.stopEffect = effect(() => {
      this.render(app.serverState.value);
    });
    this.item.show();
  }

  /** Current visible status bar text (read-only view for tests and diagnostics). */
  public get text(): string {
    return this.item.text;
  }

  /** Current status bar tooltip string (read-only view for tests and diagnostics). */
  public get tooltip(): string {
    return typeof this.item.tooltip === 'string' ? this.item.tooltip : '';
  }

  public setState(next: ServerState): void {
    this.app.serverState.value = next;
  }

  public dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.stopEffect();
    this.item.dispose();
  }

  private render(current: ServerState): void {
    if (this.disposed) return;
    const progress =
      current === ServerState.Running
        ? summarizeLoadProgress(
            this.app.loadPhase.value,
            this.app.loadProgress.value,
            this.app.pendingLoadLanguages.value,
            this.app.solutionPath.value,
          )
        : undefined;
    if (progress !== undefined) {
      this.item.text = `$(loading~spin) ${EXTENSION_NAME} · ${progress.statusText}`;
      this.item.tooltip = progress.tooltip;
      this.item.color = undefined;
      return;
    }
    this.item.text = `${ICONS[current]} ${EXTENSION_NAME}`;
    this.item.tooltip = TOOLTIPS[current];
    this.item.color = COLORS[current];
  }
}
