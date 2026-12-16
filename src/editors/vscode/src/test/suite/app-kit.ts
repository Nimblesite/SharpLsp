import * as assert from 'node:assert/strict';
import * as vscode from 'vscode';
import { App } from '../../app.js';
import { guardChannel } from '../../channel-guard.js';
import type { SharpLspExtensionApi } from '../../extension.js';
import * as log from '../../log.js';
import { EXTENSION_ID } from './test-helpers';
import { ACTIVATION_MS } from './test-timeouts';

/**
 * A root of the calling suite's own, whose log channels open and close with the
 * suite: VS Code creates a channel on disk, which no in-process test may wait for.
 * Their names are the suite's own too. VS Code keeps ONE log file per channel name,
 * so closing a second "SharpLsp" silenced the live extension for the rest of the run,
 * and every later failure in the chunk reached CI without a single log line.
 */
export function testApp(): App {
  const app = new App();
  suiteSetup(function () {
    this.timeout(ACTIVATION_MS);
    app.outputChannel.value = suiteChannel('SharpLsp Suite');
    app.traceChannel.value = suiteChannel('SharpLsp Suite Trace');
  });
  suiteTeardown(() => {
    log.dispose(app);
  });
  return app;
}

function suiteChannel(name: string): vscode.LogOutputChannel {
  return guardChannel(vscode.window.createOutputChannel(name, { log: true }));
}

/** The root of the extension VS Code itself activated. */
export async function liveApp(): Promise<App> {
  const extension = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
  assert.ok(extension, `${EXTENSION_ID} is installed in the test host`);
  return (await extension.activate()).app;
}
