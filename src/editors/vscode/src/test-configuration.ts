// Implements [TEST-BUILD-CONFIGURATION], [CONFIG-EDITOR-BRIDGE].
import { fileUri } from './paths';
import type { App } from './app.js';

/** Resolve the test build configuration for this scope on every operation. */
export async function testConfiguration(app: App, scope: string): Promise<string> {
  const client = app.client.value;
  if (client === undefined) return 'Debug';
  const resolved = await client.sendRequest<{ testing: { configuration: string } }>(
    'sharplsp/configuration',
    { scopeUri: fileUri(scope).toString() },
  );
  return resolved.testing.configuration;
}

/** One explicit global property, shared by test builds and output evaluation. */
export async function testConfigurationArgs(app: App, scope: string): Promise<string[]> {
  return [`-p:Configuration=${await testConfiguration(app, scope)}`];
}
