import { joinPath } from './paths';
import type { ActivationResult, ExecFile } from '@nimblesite/shipwright-vscode' with {
  'resolution-mode': 'import',
};
import { dotnetHostEnvironment } from './dotnetRuntime.js';

/** How the startup check runs a binary's `--version`. */
export type ProbeExec = ExecFile;

/**
 * How long one binary may take to answer `--version`. It answers in milliseconds
 * once warm, but an antivirus scan holds a first run up, and Shipwright's own 10 s
 * reported healthy sidecars as missing. Only a hang waits this long.
 */
export const STARTUP_PROBE_MS = 60_000;

/** [DIST-RUNTIME-ACQUIRE]: verify binaries before starting the language client. */
export async function verifyDeployment(
  extensionPath: string,
  dotnetPath: string,
  execFile?: ProbeExec,
): Promise<ActivationResult> {
  const { activateShipwright } = await import('@nimblesite/shipwright-vscode');
  return await activateShipwright(
    { extensionPath },
    {
      manifestPath: joinPath(extensionPath, 'shipwright.json'),
      env: { ...process.env, ...dotnetHostEnvironment(dotnetPath) },
      timeoutMs: STARTUP_PROBE_MS,
      ...(execFile === undefined ? {} : { execFile }),
    },
  );
}
