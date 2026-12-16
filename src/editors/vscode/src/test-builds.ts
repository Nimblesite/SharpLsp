// Implements [TEST-REACTIVITY-BUILD]: host output observations feed the same signal as tasks.
import { Disposable, workspace } from 'vscode';
import { State, type LanguageClient } from 'vscode-languageclient/node';
import { effect } from './signals';
import { error } from './log';
import { getErrorMessage } from './utils';
import { buildWatchTargets } from './test-targets';
import type { App } from './app.js';

/** Reattach monitoring after restart and follow solution selection outside workspace folders. */
export function wireBuildDiscovery(app: App, client: LanguageClient): Disposable {
  const update = (): void => {
    const targets = buildWatchTargets(app);
    if (!app.serverRunning.value || client.state !== State.Running) return;
    void client.sendNotification('sharplsp/watchBuilds', { targets }).catch((cause: unknown) => {
      error(app, `Build monitoring subscription failed: ${getErrorMessage(cause)}`);
    });
  };
  return Disposable.from(
    client.onNotification('sharplsp/buildCompleted', () => {
      app.buildCompleted.value += 1;
    }),
    workspace.onDidChangeWorkspaceFolders(update),
    { dispose: effect(update) },
  );
}
