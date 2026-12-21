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
} from '../../verify-scaffold.js';
import { enableVerifiers } from '../../verify-wizard.js';
import { activeLspClient } from './context-menu-kit';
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

  test('scaffolds starter proofs and has the host merge sharplsp.toml without clobbering', async () => {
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

      const enabled = await enableVerifiers(activeLspClient(), root, ['muro', 'leantesting']);
      assert.strictEqual(fs.realpathSync(enabled.configPath), fs.realpathSync(tomlPath));
      assert.deepStrictEqual(enabled.verifiers, ['muro', 'leantesting']);
      const first = scaffoldVerification(target, ['muro', 'leantesting']);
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
      const again = await enableVerifiers(activeLspClient(), root, ['muro', 'lean']);
      assert.deepStrictEqual(again.verifiers, ['muro', 'leantesting', 'lean']);
      const second = scaffoldVerification(target, ['muro', 'lean']);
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

      // Interaction 6: workspace-level LeanTesting scaffold includes both F# (first) and C#.
      const wsDir = path.join(root, 'WorkspaceRoot');
      fs.mkdirSync(wsDir, { recursive: true });
      const [wsTarget] = discoverWizardTargets([], [wsDir]);
      assert.ok(wsTarget !== undefined);
      const wsScaffold = scaffoldVerification(wsTarget, ['leantesting']);
      assert.ok(wsScaffold.createdFiles.some((f) => f.endsWith('leantesting.json')));
      const ltJson = JSON.parse(fs.readFileSync(path.join(wsDir, 'leantesting.json'), 'utf8')) as {
        sources: { include: string[] };
      };
      assert.deepStrictEqual(ltJson.sources.include, ['**/*.fs', '**/*.cs']);

      // Interaction 7: Sizzle on C# scaffolds C# contracts (never a duplicate .lean file).
      const csDir = path.join(root, 'Contracts.Cs');
      fs.mkdirSync(csDir, { recursive: true });
      const csProj = path.join(csDir, 'Contracts.Cs.csproj');
      fs.writeFileSync(csProj, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');
      const [csTarget] = discoverWizardTargets([csProj], []);
      assert.ok(csTarget !== undefined);
      const sizzleScaffold = scaffoldVerification(csTarget, ['sizzle']);
      assert.ok(sizzleScaffold.primaryProofFile?.endsWith('ContractsCsContracts.cs') === true);
      assert.ok(fs.existsSync(path.join(csDir, 'ContractsCsContracts.cs')));
      assert.ok(!fs.existsSync(path.join(csDir, 'proofs', 'ContractsCsContracts.lean')));
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
