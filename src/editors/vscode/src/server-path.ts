import * as fs from 'node:fs';
import { type ExtensionContext, workspace } from 'vscode';
import * as config from './config.js';
import { SERVER_BINARY, SERVER_BINARY_WIN } from './constants.js';
import { joinPath } from './paths';
import { detectRuntimePlatform } from './platform.js';

/**
 * Resolve the sharplsp binary path.
 *
 * Priority:
 *   1. User-configured `sharplsp.lspPath`
 *   2. `SHARPLSP_EXECUTABLE_PATH` for test and development runs
 *   3. Bundled binary in `<extension>/bin/<platform>/`
 *   4. Bundled binary in `<extension>/bin/`
 *   5. Binary name on `$PATH` (client resolves via shell)
 */
export function resolveServerPath(context: ExtensionContext): string | undefined {
  const configured = expandPath(config.serverPath());
  if (configured !== '' && fs.existsSync(configured)) {
    return configured;
  }

  const envPath = process.env.SHARPLSP_EXECUTABLE_PATH;
  if (envPath !== undefined && envPath !== '' && fs.existsSync(envPath)) {
    return envPath;
  }

  const binaryName = process.platform === 'win32' ? SERVER_BINARY_WIN : SERVER_BINARY;
  const platform = detectRuntimePlatform();

  const bundled = joinPath(context.extensionPath, 'bin', platform, binaryName);
  if (fs.existsSync(bundled)) {
    return bundled;
  }

  const bundledBinary = joinPath(context.extensionPath, 'bin', binaryName);
  if (fs.existsSync(bundledBinary)) {
    return bundledBinary;
  }

  // Dev fallback: look for a Cargo debug build three levels above the extension dir.
  // Extension lives at <repo>/src/editors/vscode, so ../../../target/debug/<binary> is the repo build.
  const devBuild = joinPath(context.extensionPath, '..', '..', '..', 'target', 'debug', binaryName);
  if (fs.existsSync(devBuild)) {
    return devBuild;
  }

  // Fall back to PATH — the language client resolves the command via the shell.
  return binaryName;
}

/** Expand ${workspaceFolder} in a user-configured path. */
function expandPath(raw: string): string {
  if (!raw.includes('${workspaceFolder}')) return raw;
  const folder = workspace.workspaceFolders?.[0]?.uri.fsPath ?? '';
  return raw.replace('${workspaceFolder}', folder);
}
