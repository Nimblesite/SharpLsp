/**
 * Guided "Add Formal Verification" wizard (`sharplsp.verify.add`): F#-first
 * target ordering, live `muro` + `lean` provider probing honoring Workspace
 * Trust, atomic starter proof + `sharplsp.toml` scaffolding, rollback, and
 * full UI prompt/dismiss/error paths.
 * Covers [VERIFY-UI-WIZARD], [VERIFY-CONFIG], [VERIFY-INVARIANTS-SAFETY], [VERIFY-TESTING].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { App } from '../../app.js';
import { CMD_VERIFY_ADD } from '../../constants.js';
import {
  discoverWizardTargets,
  probeProviders,
  providersForTarget,
  scaffoldVerification,
} from '../../verify-scaffold.js';
import { enableVerifiers, runAddVerificationWizard } from '../../verify-wizard.js';
import { activeLspClient } from './context-menu-kit';
import { assertReachableCommand } from './extension-manifest-kit';
import { installUiStubs } from './ui-stubs';

suite('Add Formal Verification wizard — F# first, live verifiers only, safe scaffolding', () => {
  test('sharplsp.verify.add is contributed and registered with localized title', async () => {
    const palette = await vscode.commands.getCommands(true);
    assertReachableCommand(CMD_VERIFY_ADD, palette);
  });

  test('orders F# projects ahead of C# projects and offers only live engine verifiers (muro, lean)', () => {
    const targets = discoverWizardTargets(
      ['/w/App.Cs/App.Cs.csproj', '/w/Core.Fs/Core.Fs.fsproj', '/w/Alpha.Fs/Alpha.Fs.fsproj'],
      ['/w'],
    );
    assert.deepStrictEqual(
      targets.map((t) => [t.label, t.kind]),
      [
        ['Alpha.Fs', 'fsharp'],
        ['Core.Fs', 'fsharp'],
        ['App.Cs', 'csharp'],
        ['w', 'workspace'],
      ],
      'F# projects must appear first, then C# projects, then workspace roots',
    );
    for (const kind of ['fsharp', 'csharp', 'workspace'] as const) {
      assert.deepStrictEqual(
        providersForTarget(kind).map((p) => p.id),
        ['muro', 'lean'],
        `${kind} offers only verifiers the engine executes ([SHARPLSP-ARCHITECTURE-NO-HALF-BAKED])`,
      );
    }
  });

  test('scaffolds starter proofs and has the host merge sharplsp.toml without clobbering', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-verify-wiz-'));
    try {
      const fsDir = path.join(root, 'Ledger.Fs');
      fs.mkdirSync(fsDir, { recursive: true });
      const fsProj = path.join(fsDir, 'Ledger.Fs.fsproj');
      fs.writeFileSync(fsProj, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');

      // Interaction 1: scaffold Muro on an F# project with existing sharplsp.toml.
      const tomlPath = path.join(root, 'sharplsp.toml');
      fs.writeFileSync(tomlPath, '[server]\ndebounce_ms = 200\n', 'utf8');
      const [target] = discoverWizardTargets([fsProj], [root]);
      assert.ok(target !== undefined);

      const enabled = await enableVerifiers(activeLspClient(), root, ['muro']);
      assert.strictEqual(fs.realpathSync(enabled.configPath), fs.realpathSync(tomlPath));
      assert.deepStrictEqual(enabled.verifiers, ['muro']);
      const first = scaffoldVerification(target, ['muro']);
      assert.ok(first.primaryProofFile?.endsWith('.muro') === true);
      assert.ok(fs.existsSync(path.join(fsDir, 'proofs', 'LedgerFs.muro')));
      const tomlAfterFirst = fs.readFileSync(tomlPath, 'utf8');
      assert.match(tomlAfterFirst, /debounce_ms = 200/);
      assert.match(tomlAfterFirst, /verifiers = \["muro"\]/);

      // Interaction 2: running again merges Lean without overwriting custom Muro edits.
      const muroPath = path.join(fsDir, 'proofs', 'LedgerFs.muro');
      fs.writeFileSync(muroPath, '-- user customized book\n', 'utf8');
      const again = await enableVerifiers(activeLspClient(), root, ['muro', 'lean']);
      assert.deepStrictEqual(again.verifiers, ['muro', 'lean']);
      const second = scaffoldVerification(target, ['muro', 'lean']);
      assert.strictEqual(fs.readFileSync(muroPath, 'utf8'), '-- user customized book\n');
      assert.strictEqual(second.createdFiles.length, 1);
      assert.ok(fs.existsSync(path.join(fsDir, 'proofs', 'LedgerFs.lean')));
      const tomlAfterSecond = fs.readFileSync(tomlPath, 'utf8');
      assert.match(tomlAfterSecond, /verifiers = \["muro", "lean"\]/);

      // Interaction 3: untrusted workspaces ignore configured custom binary paths.
      const fakeBin = path.join(root, 'fake-muro');
      fs.writeFileSync(fakeBin, '#!/bin/sh\n', 'utf8');
      const trustedProbe = probeProviders('fsharp', { muro: fakeBin }, true, '').find(
        (p) => p.descriptor.id === 'muro',
      );
      const untrustedProbe = probeProviders('fsharp', { muro: fakeBin }, false, '').find(
        (p) => p.descriptor.id === 'muro',
      );
      assert.strictEqual(trustedProbe?.available, true);
      assert.strictEqual(untrustedProbe?.available, false);

      // Interaction 4: the host keeps comments, `[ verify ]` spacing and multi-line arrays,
      // and refuses to write a configuration it would not load.
      fs.writeFileSync(
        tomlPath,
        '# team\n[ verify ]\nverifiers = [\n  "lean", # kernel\n]\n\n[fsharp]\nenabled = true\n',
        'utf8',
      );
      await enableVerifiers(activeLspClient(), root, ['muro']);
      const merged = fs.readFileSync(tomlPath, 'utf8');
      assert.match(merged, /# team/);
      assert.match(merged, /# kernel/);
      assert.match(merged, /"lean", "muro"/);
      assert.strictEqual(merged.match(/verify \]/g)?.length, 1, 'no second [verify] table');
      assert.match(merged, /\[fsharp\]\nenabled = true/);
      fs.writeFileSync(tomlPath, '[verify]\ntimeout_secs = 0\n', 'utf8');
      await assert.rejects(enableVerifiers(activeLspClient(), root, ['muro']));
      assert.strictEqual(fs.readFileSync(tomlPath, 'utf8'), '[verify]\ntimeout_secs = 0\n');

      // Interaction 5: a project named with a leading digit still gets valid Muro and Lean names.
      const gameDir = path.join(root, '2048Game');
      fs.mkdirSync(gameDir, { recursive: true });
      const gameProj = path.join(gameDir, '2048Game.fsproj');
      fs.writeFileSync(gameProj, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');
      const [game] = discoverWizardTargets([gameProj], []);
      assert.ok(game !== undefined);
      const scaffolded = scaffoldVerification(game, ['muro', 'lean']);
      assert.strictEqual(scaffolded.createdFiles.length, 2);
      const book = fs.readFileSync(path.join(gameDir, 'proofs', 'Proofs2048Game.muro'), 'utf8');
      const lean = fs.readFileSync(path.join(gameDir, 'proofs', 'Proofs2048Game.lean'), 'utf8');
      assert.match(book, /^def [A-Za-z_]/m, 'a Muro name starts with a letter or _');
      assert.doesNotMatch(book, /^def \d/m);
      assert.match(lean, /^namespace Proofs2048Game$/m, 'a Lean namespace starts with a letter');

      // Interaction 6: wizard prompt dismissal and server-stopped error path roll back cleanly.
      const freshApp = new App();
      const stubDismiss = installUiStubs();
      stubDismiss.queuePick(undefined);
      try {
        const dismissed = await runAddVerificationWizard(freshApp);
        assert.strictEqual(dismissed, undefined, 'dismissing step 1 cancels cleanly');
      } finally {
        stubDismiss.restore();
      }

      const rollDir = path.join(root, 'Rollback.Cs');
      fs.mkdirSync(rollDir, { recursive: true });
      const rollProj = path.join(rollDir, 'Rollback.Cs.csproj');
      fs.writeFileSync(rollProj, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');
      const stubNoServer = installUiStubs();
      stubNoServer.queuePick((items) => items.slice(0, 1));
      try {
        const result = await runAddVerificationWizard(freshApp, {
          projectFilePath: rollProj,
        } as never);
        assert.strictEqual(result, undefined, 'no running LSP reports error cleanly');
        assert.strictEqual(stubNoServer.log.quickPickItems.length, 1, 'wizard offered step 2');
        assert.ok(
          stubNoServer.log.errorMessages.some((msg) => msg.includes('not running')),
          'user sees clear server-not-running error message',
        );
        assert.ok(
          !fs.existsSync(path.join(rollDir, 'proofs', 'RollbackCs.muro')),
          'failed enableVerifiers rolls back newly scaffolded starter files',
        );
      } finally {
        stubNoServer.restore();
      }
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
