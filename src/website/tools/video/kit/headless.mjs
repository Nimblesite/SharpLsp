// Implements [WEB-DESIGN-MEDIA]. The isolated VS Code with no window: Microsoft's
// own VS Code server, with the packaged VSIX installed, drawn by a headless
// browser. The workbench and the extension are the ones users get, and nothing
// appears on the screen of whoever is working at the machine meanwhile.
// Prerequisite: run `code serve-web` once, which downloads the server.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { chromium } from '@playwright/test';
import { FILM_SETTINGS, SCRATCH, editorEnv, frameWindow, freePort, vsix, workbenchPage, writeSettings } from './editor.mjs';

/** The newest VS Code server `code serve-web` downloaded. */
function serverRoot() {
  const home = path.join(os.homedir(), '.vscode/cli/serve-web');
  const builds = fs.existsSync(home) ? fs.readdirSync(home).map((name) => path.join(home, name)) : [];
  const [newest] = builds
    .filter((build) => fs.existsSync(path.join(build, 'out/server-main.js')))
    .sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
  if (!newest) throw new Error(`no VS Code server under ${home}: run \`code serve-web\` once`);
  return newest;
}

/** Run the server's command line on the profile `root`: installing, or serving. */
const serverArgs = (root, args) => ['--server-data-dir', root, '--accept-server-license-terms', '--telemetry-level', 'off', ...args];

function install(server, root) {
  if (!fs.existsSync(vsix)) throw new Error(`${vsix} missing: run make _build-vsix VSIX_PREBUILT=1`);
  const command = [path.join(server, 'out/server-main.js'), ...serverArgs(root, ['--install-extension', vsix])];
  const result = spawnSync(path.join(server, 'node'), command, { env: editorEnv(), encoding: 'utf8' });
  if (result.status !== 0) throw new Error(`installing ${vsix} failed: ${result.stderr}`);
}

async function waitForServer(port) {
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    if (await fetch(`http://127.0.0.1:${port}/version`).then((r) => r.ok).catch(() => false)) return;
    await new Promise((resolve) => setTimeout(resolve, 300));
  }
  throw new Error(`the VS Code server never answered on port ${port}`);
}

/** Start a server on `root` for the shoot; resolves to its process and port. */
async function serve(server, root) {
  const port = await freePort();
  const args = ['--host', '127.0.0.1', '--port', String(port), '--without-connection-token', '--disable-workspace-trust'];
  const child = spawn(path.join(server, 'node'), [path.join(server, 'out/server-main.js'), ...serverArgs(root, args)], { stdio: 'ignore', env: editorEnv() });
  await waitForServer(port);
  return { child, port };
}

async function close(browser, child, root) {
  await browser.close().catch(() => undefined);
  const exited = new Promise((resolve) => child.once('exit', resolve));
  child.kill();
  await exited;
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 });
}

/** The same editor as `launchVsCode`, without a window; `close()` ends only what this module spawned. */
export async function launchHeadless({ workspace, width = 1600, height = 1000 }) {
  const root = fs.mkdtempSync(path.join(SCRATCH, 'slsp-film-'));
  writeSettings(path.join(root, 'data/Machine'), FILM_SETTINGS);
  const server = serverRoot();
  install(server, root);
  const { child, port } = await serve(server, root);
  const browser = await chromium.launch();
  const context = await browser.newContext({ viewport: { width, height } });
  await (await context.newPage()).goto(`http://127.0.0.1:${port}/?folder=${encodeURIComponent(workspace)}`);
  const page = await workbenchPage(browser);
  const cdp = await frameWindow(page, width, height);
  return { page, cdp, logs: path.join(root, 'data/logs'), close: () => close(browser, child, root) };
}
