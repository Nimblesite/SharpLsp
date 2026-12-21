/**
 * Guided "Add Formal Verification" wizard (`sharplsp.verify.add`): F#-first
 * target ordering, C#-only Sizzle filtering, Workspace Trust tool probing,
 * starter proof + `sharplsp.toml` scaffolding, and manifest registration.
 * Covers [VERIFY-UI-WIZARD], [VERIFY-ADAPTERS-SIZZLE], [VERIFY-CONFIG], [VERIFY-TESTING].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { CMD_VERIFY_ADD } from '../../constants.js';
import {
  discoverWizardTargets,
  probeProviders,
  providersForTarget,
  scaffoldVerification,
  upsertVerifyToml,
} from '../../verify-scaffold.js';
import { assertReachableCommand } from './extension-manifest-kit';

suite('Add Formal Verification wizard — F# first, Sizzle C#-only, safe scaffolding', () => {
  test('sharplsp.verify.add is contributed and registered with localized title', async () => {
    const palette = await vscode.commands.getCommands(true);
    assertReachableCommand(CMD_VERIFY_ADD, palette);
  });

  test('orders F# projects ahead of C# projects and hides Sizzle on F#', () => {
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

    const fsProviders = providersForTarget('fsharp').map((p) => p.id);
    assert.ok(fsProviders.includes('muro') && fsProviders.includes('lean'));
    assert.ok(fsProviders.includes('leantesting') && fsProviders.includes('leancil'));
    assert.ok(!fsProviders.includes('sizzle'), 'Sizzle must never be offered on F# projects');

    const csProviders = providersForTarget('csharp').map((p) => p.id);
    assert.ok(csProviders.includes('sizzle'), 'Sizzle is offered on C# projects');
  });

  test('scaffolds starter proofs and updates sharplsp.toml without clobbering existing files', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-verify-wiz-'));
    try {
      const fsDir = path.join(root, 'Ledger.Fs');
      fs.mkdirSync(fsDir, { recursive: true });
      const fsProj = path.join(fsDir, 'Ledger.Fs.fsproj');
      fs.writeFileSync(fsProj, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');

      // Interaction 1: scaffold Muro + LeanTesting on an F# project with existing sharplsp.toml.
      const tomlPath = path.join(root, 'sharplsp.toml');
      fs.writeFileSync(tomlPath, '[server]\ndebounce_ms = 200\n', 'utf8');
      const [target] = discoverWizardTargets([fsProj], [root]);
      assert.ok(target !== undefined);

      const first = scaffoldVerification(target, ['muro', 'leantesting'], root);
      assert.strictEqual(first.tomlPath, tomlPath);
      assert.ok(first.primaryProofFile?.endsWith('.muro') === true);
      assert.ok(fs.existsSync(path.join(fsDir, 'proofs', 'LedgerFs.muro')));
      assert.ok(fs.existsSync(path.join(fsDir, 'proofs', 'LedgerFs.lean')));
      assert.ok(fs.existsSync(path.join(fsDir, 'leantesting.json')));
      const tomlAfterFirst = fs.readFileSync(tomlPath, 'utf8');
      assert.match(tomlAfterFirst, /debounce_ms = 200/);
      assert.match(tomlAfterFirst, /verifiers = \["muro", "leantesting"\]/);

      // Interaction 2: running again merges new verifiers without overwriting custom proof edits.
      const muroPath = path.join(fsDir, 'proofs', 'LedgerFs.muro');
      fs.writeFileSync(muroPath, '-- user customized book\n', 'utf8');
      const second = scaffoldVerification(target, ['muro', 'lean'], root);
      assert.strictEqual(fs.readFileSync(muroPath, 'utf8'), '-- user customized book\n');
      assert.strictEqual(second.createdFiles.length, 0);
      const tomlAfterSecond = fs.readFileSync(tomlPath, 'utf8');
      assert.match(tomlAfterSecond, /verifiers = \["muro", "leantesting", "lean"\]/);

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

      // Interaction 4: upsert preserves trailing TOML sections after [verify].
      const merged = upsertVerifyToml(
        '[verify]\nverify_on_save = true\n\n[fsharp]\nenabled = true\n',
        ['muro'],
      );
      assert.match(merged, /\[verify\]\nverifiers = \["muro"\]\nverify_on_save = true/);
      assert.match(merged, /\[fsharp\]\nenabled = true/);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
