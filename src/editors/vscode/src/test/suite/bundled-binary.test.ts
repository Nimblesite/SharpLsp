// End-to-end bundle verification for [BINARY-VERIFY].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { STARTUP_PROBE_MS, verifyDeployment, type ProbeExec } from '../../deployment.js';
import { detectRuntimePlatform, exeName } from '../../platform.js';
import { comparablePath } from './test-helpers.js';
import { COMMAND_MS, SETTLE_MS } from './test-timeouts';

const extensionId = 'nimblesite.sharplsp';
const lspComponentId = 'sharplsp';
const envVarsThatBypassBundledResolution = [
  'SHARPLSP_EXECUTABLE_PATH',
  'SHARPLSP_LSP_PATH',
  'SHARPLSP_BINARY_DIR',
  'FORGE_LSP_PATH',
  'FORGE_BINARY_DIR',
] as const;
const envVarsThatBypassBundledResolutionSet = new Set<string>(envVarsThatBypassBundledResolution);

suite('Bundled binary resolution', () => {
  test('sharplsp resolves from bundled source', async function () {
    this.timeout(COMMAND_MS + 5_000);

    const { activateShipwright } = await import('@nimblesite/shipwright-vscode');
    const platform = detectRuntimePlatform();
    const ext = vscode.extensions.getExtension(extensionId);
    assert.ok(ext !== undefined, `${extensionId} must be loaded in the VS Code test host`);

    const bundledBin = path.join(ext.extensionPath, 'bin', platform, exeName('sharplsp'));
    assert.ok(fs.existsSync(bundledBin), `Bundled binary must exist at ${bundledBin}`);

    for (const name of envVarsThatBypassBundledResolution) {
      assert.strictEqual(process.env[name], undefined, `${name} must be unset in VSIX tests`);
    }

    const result = await activateShipwright(ext, {
      env: sanitizedEnv(),
      manifestPath: path.join(ext.extensionPath, 'shipwright.json'),
      pathEntries: sidecarPathEntries(ext.extensionPath),
      showMessages: false,
      timeoutMs: SETTLE_MS,
    });

    const lspDiag = result.diagnostics.find(
      (diagnostic) => diagnostic.componentId === lspComponentId,
    );
    assert.ok(lspDiag !== undefined, `${lspComponentId} diagnostic must be present`);
    assert.strictEqual(lspDiag.resolution.status, 'ok');
    assert.strictEqual(lspDiag.resolution.source, 'bundled');
    const resolvedPath = lspDiag.resolution.path;
    assert.ok(
      typeof resolvedPath === 'string',
      'a bundled resolution must report the path it resolved to',
    );
    assert.strictEqual(comparablePath(resolvedPath), comparablePath(bundledBin));
  });
});

/** How a stand-in for the operating system starts one binary: how long it takes to answer. */
type StartTimes = (file: string) => number | 'hangs' | 'absent';

/**
 * Runs `--version` the way `execFile` does, on a clock of its own: a binary that
 * needs longer than the caller allows is killed, exactly as the real one is.
 */
function execTaking(startTimes: StartTimes, asked: string[]): ProbeExec {
  return (file, _args, options, callback) => {
    asked.push(file);
    const takes = startTimes(file);
    if (takes === 'absent') {
      callback(Object.assign(new Error(`spawn ${file} ENOENT`), { code: 'ENOENT' }), '', '');
    } else if (takes === 'hangs' || takes > (options.timeout ?? Number.POSITIVE_INFINITY)) {
      callback(Object.assign(new Error('killed'), { killed: true, signal: 'SIGTERM' }), '', '');
    } else {
      callback(null, `${path.basename(file, '.exe')} 0.1.0\n`, '');
    }
  };
}

suite(
  '[DIST-RUNTIME-ACQUIRE] the startup check on a machine that is slow to start binaries',
  () => {
    const root = (): string => {
      const ext = vscode.extensions.getExtension(extensionId);
      assert.ok(ext !== undefined, `${extensionId} must be loaded in the VS Code test host`);
      return ext.extensionPath;
    };
    const bundled = (file: string): boolean =>
      comparablePath(file).startsWith(comparablePath(path.join(root(), 'bin')));
    const components = [lspComponentId, 'sharplsp-sidecar-csharp', 'sharplsp-sidecar-fsharp'];

    test('bundled binaries a first-run scan holds up for 45 s start; they are not "missing"', async () => {
      for (const seconds of [0, 9, 11, 25, 45]) {
        const asked: string[] = [];
        const exec = execTaking((file) => (bundled(file) ? seconds * 1_000 : 'absent'), asked);
        const result = await verifyDeployment(root(), 'dotnet', exec);
        const when = `when each binary takes ${seconds.toString()} s to answer`;
        const blocking = result.diagnostics.filter((each) => each.blocking);
        assert.deepStrictEqual(
          blocking.map((each) => each.message),
          [],
          `the language server must start ${when}`,
        );
        assert.deepStrictEqual(
          result.diagnostics.map((each) => [each.componentId, each.resolution.source]),
          components.map((id) => [id, 'bundled']),
          `every component is the bundled one ${when}`,
        );
        assert.equal(asked.filter(bundled).length, components.length, `each is asked once ${when}`);
      }
    });

    test('a binary that never answers, or is not there, still blocks the start', async () => {
      assert.ok(STARTUP_PROBE_MS > 45_000, 'the check outlasts a first-run scan');
      assert.ok(STARTUP_PROBE_MS <= 60_000, 'the check is bounded, so a hang is still reported');
      for (const broken of ['hangs', 'absent'] as const) {
        const exec = execTaking(
          (file) => (bundled(file) && !file.includes('fsharp') ? 0 : broken),
          [],
        );
        const result = await verifyDeployment(root(), 'dotnet', exec);
        assert.equal(result.ok, false, `a sidecar that ${broken} must block`);
        assert.deepStrictEqual(
          result.diagnostics.filter((each) => each.blocking).map((each) => each.componentId),
          ['sharplsp-sidecar-fsharp'],
          'only the broken component is blamed',
        );
      }
    });
  },
);

// Implements [DIST-VSIX-ASSET-INTEGRITY]. The icon files are tracked as
// symlinks into docs/designs/logo/; on checkouts without core.symlinks Git
// materializes them as text stubs, which vsce would package as broken icons.
// `npm run pretest` resolves the stubs (src/build/vsix/resolve-symlink-stubs.mjs)
// before this suite runs, so a failure here means the resolver regressed or
// was unwired.
suite('[DIST-VSIX-ASSET-INTEGRITY] packaged icon assets', () => {
  test('manifest-referenced icons are real images, not symlink text stubs', () => {
    const ext = vscode.extensions.getExtension(extensionId);
    assert.ok(ext !== undefined, `${extensionId} must be loaded in the VS Code test host`);
    const iconRel: string | undefined = ext.packageJSON.icon;
    assert.ok(iconRel, 'package.json must declare a marketplace icon');
    const iconsDir = path.dirname(path.join(ext.extensionPath, iconRel));

    for (const name of fs.readdirSync(iconsDir)) {
      const assetPath = path.join(iconsDir, name);
      if (fs.lstatSync(assetPath).isSymbolicLink()) {
        continue; // Real OS symlink — vsce reads the target's content.
      }
      const content = fs.readFileSync(assetPath);
      const looksLikeStub =
        content.length < 1024 && /^\.{1,2}\//.test(content.toString('utf8').trim());
      assert.ok(
        !looksLikeStub,
        `${name} is a symlink text stub — packaging would ship a broken icon. ` +
          'Run `node src/build/vsix/resolve-symlink-stubs.mjs src/editors/vscode/icons` ' +
          '(auto-run by npm pretest / vscode:prepublish).',
      );
      if (name.endsWith('.png')) {
        assert.deepStrictEqual(
          [...content.subarray(0, 4)],
          [0x89, 0x50, 0x4e, 0x47],
          `${name} must start with PNG magic bytes`,
        );
      }
      if (name.endsWith('.svg')) {
        assert.match(content.toString('utf8'), /<svg[\s>]/, `${name} must contain <svg markup`);
      }
    }
  });
});

function sanitizedEnv(): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (!envVarsThatBypassBundledResolutionSet.has(name)) {
      env[name] = value;
    }
  }
  return env;
}

function sidecarPathEntries(extensionPath: string): string[] {
  const repoRoot = path.resolve(extensionPath, '..', '..', '..');
  return [
    path.join(repoRoot, 'target', 'sidecar-csharp'),
    path.join(repoRoot, 'target', 'sidecar-fsharp'),
  ].filter((entry) => fs.existsSync(entry));
}
