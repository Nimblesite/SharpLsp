import * as assert from 'node:assert/strict';
import * as vscode from 'vscode';
import { App } from '../../app.js';
import type { SharpLspExtensionApi } from '../../extension.js';
import * as log from '../../log.js';
import { EXTENSION_ID } from './test-helpers';
import { ACTIVATION_MS } from './test-timeouts';

/**
 * A root of the calling suite's own, whose log channels open and close with the
 * suite: VS Code creates a channel on disk, which no in-process test may wait for.
 */
export function testApp(): App {
  const app = new App();
  suiteSetup(function () {
    this.timeout(ACTIVATION_MS);
    log.output(app);
    log.trace(app);
  });
  suiteTeardown(() => {
    log.dispose(app);
  });
  return app;
}

/** The root of the extension VS Code itself activated. */
export async function liveApp(): Promise<App> {
  const extension = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
  assert.ok(extension, `${EXTENSION_ID} is installed in the test host`);
  return (await extension.activate()).app;
}
