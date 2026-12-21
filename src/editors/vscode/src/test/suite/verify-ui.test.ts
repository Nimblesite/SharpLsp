/**
 * End-to-end verification of `@nimblesite/lsp-profiler-ui`'s `verify` UI and
 * `VerifyHost` LSP wiring on SharpLsp: manifest & command registration, live
 * Rust host `sharplsp.lspVerify.*` round-trips over real `.muro`/`.lean` files,
 * soundness across every verdict × freshness permutation, CodeLens/CodeAction
 * command remapping + `target_language` honouring, and store reset on stop.
 * Covers [VERIFY-UI-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS],
 * [VERIFY-ARCHITECTURE-LSP], [VERIFY-INVARIANTS-SOUNDNESS], [VERIFY-TESTING].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import type { verify } from '@nimblesite/lsp-profiler-ui';
import { DOCUMENT_SELECTOR } from '../../client.js';
import {
  CMD_VERIFY_ADD,
  CMD_VERIFY_DETECT_TOOLS,
  CMD_VERIFY_FILE,
  CMD_VERIFY_GENERATE_TESTS,
  CMD_VERIFY_WORKSPACE,
  VIEW_VERIFY_EXPLORER,
} from '../../constants.js';
import type { SharpLspExtensionApi } from '../../extension.js';
import { remapVerifyCommand, resolveTargetLanguage } from '../../verify-host.js';
import { activeLspClient } from './context-menu-kit';
import { assertReachableCommand } from './extension-manifest-kit';
import { authoredPackageJson } from './run-debug-kit';
import { EXTENSION_ID } from './test-helpers';
import { LSP_RESPONSE_MS } from './test-timeouts';
import { installUiStubs } from './ui-stubs';

function makeObligation(
  filePath: string,
  verifierId: string,
  id: string,
  verdict: verify.Wire.Verdict,
  freshness: verify.Wire.Freshness,
): verify.Wire.VerificationObligation {
  return {
    id,
    name: id,
    verifier_id: verifierId,
    kind: { kind: verifierId === 'muro' ? 'Evidence' : 'Theorem' },
    verdict,
    freshness,
    file_path: filePath,
    range: { start_line: 0, start_col: 0, end_line: 0, end_col: 12 },
    axioms: [],
    has_hole: verdict.kind === 'Unknown' && verdict.reason.kind === 'Hole',
    parties: [],
  };
}

function makeFileReport(
  filePath: string,
  verifierId: string,
  verdict: verify.Wire.Verdict,
  freshness: verify.Wire.Freshness,
): verify.Wire.VerificationFileReport {
  return {
    file_path: filePath,
    verifier_id: verifierId,
    generation: 1,
    verdict,
    freshness,
    duration_ms: 15,
    diagnostics: [],
    artifacts: [],
    witnesses: [],
    obligations: [makeObligation(filePath, verifierId, 'law-ok', verdict, freshness)],
  };
}

suite('Formal verification UI — live LSP, Proof Explorer, badges, and permutations', () => {
  test('mounts verify UI, round-trips real host commands, enforces soundness permutations, and remaps actions', async function () {
    this.timeout(LSP_RESPONSE_MS * 3);
    const ext = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
    assert.ok(ext !== undefined, 'SharpLsp extension must be installed');
    const api = await ext.activate();
    const mounted = api.verify;
    assert.ok(mounted !== undefined, 'activate() mounts verify UI');

    // Interaction 1: every formal-verification command & Proof Explorer view is contributed cleanly.
    const palette = await vscode.commands.getCommands(true);
    for (const command of [
      CMD_VERIFY_ADD,
      CMD_VERIFY_FILE,
      CMD_VERIFY_WORKSPACE,
      CMD_VERIFY_GENERATE_TESTS,
      CMD_VERIFY_DETECT_TOOLS,
    ]) {
      const entry = assertReachableCommand(command, palette);
      assert.ok(entry.title && entry.title.length > 0, `${command} has a localized title`);
      assert.strictEqual(entry.category, 'SharpLsp', `${command} sits in SharpLsp category`);
    }
    const views =
      (
        authoredPackageJson().contributes?.views as
          Record<string, readonly { readonly id: string }[]> | undefined
      )?.['sharplsp-explorer'] ?? [];
    assert.ok(
      views.some((v) => v.id === VIEW_VERIFY_EXPLORER),
      'Proof Explorer view is contributed under sharplsp-explorer',
    );

    // Interaction 2: live round-trip to the real Rust host's VerifyHost commands over real proof files.
    const lsp = activeLspClient();
    const caps = await lsp.sendRequest<verify.Wire.VerifyCapabilities>('workspace/executeCommand', {
      command: 'sharplsp.lspVerify.capabilities',
      arguments: [{}],
    });
    const ids = caps.verifiers.map((v) => v.id);
    assert.ok(ids.includes('muro'), 'host advertises Muro verifier');
    assert.ok(ids.includes('lean'), 'host advertises Lean 4 verifier');
    const muroCap = caps.verifiers.find((v) => v.id === 'muro');
    assert.strictEqual(muroCap?.capabilities.code_generation, true);
    assert.strictEqual(muroCap?.capabilities.batch_check, true);
    const leanCap = caps.verifiers.find((v) => v.id === 'lean');
    assert.strictEqual(leanCap?.capabilities.axiom_audit, true);

    const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-verify-live-'));
    try {
      const muroFile = path.join(tmpRoot, 'proofs', 'Ledger.muro');
      const leanFile = path.join(tmpRoot, 'proofs', 'Clamp.lean');
      fs.mkdirSync(path.dirname(muroFile), { recursive: true });
      fs.writeFileSync(muroFile, 'def ok : evidence {1 ≡ 1 : Nat} := refl\n', 'utf8');
      fs.writeFileSync(leanFile, 'theorem ok : 1 = 1 := rfl\n', 'utf8');

      const detected = await lsp.sendRequest<verify.Wire.ToolDetectionReport>(
        'workspace/executeCommand',
        { command: 'sharplsp.lspVerify.detectTools', arguments: [{ workspace_root: tmpRoot }] },
      );
      const muroTools = detected.tools.find((t) => t.verifier_id === 'muro');
      const leanTools = detected.tools.find((t) => t.verifier_id === 'lean');
      assert.ok(
        (muroTools?.detected_files.length ?? 0) >= 1,
        'detectTools discovers real .muro files in workspace',
      );
      assert.ok(
        (leanTools?.detected_files.length ?? 0) >= 1,
        'detectTools discovers real .lean files in workspace',
      );

      // Interaction 3: soundness across verdict × freshness permutations on Proof Explorer & badges.
      const fsProof = vscode.Uri.file(muroFile).fsPath;
      const csProof = vscode.Uri.file(leanFile).fsPath;
      const provedCurrentBadge = (() => {
        mounted.ui.store.workspaceReport.value = {
          generation: 1,
          verdict: { kind: 'Proved' },
          freshness: { kind: 'Current' },
          proved_count: 1,
          failed_count: 0,
          unknown_count: 0,
          stale_count: 0,
          coverage: [],
          files: [makeFileReport(fsProof, 'muro', { kind: 'Proved' }, { kind: 'Current' })],
        };
        return mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(fsProof));
      })();
      assert.ok(provedCurrentBadge?.badge, 'Proved + Current gets a badge');

      const nonProvedPermutations: readonly [verify.Wire.Verdict, verify.Wire.Freshness, string][] =
        [
          [{ kind: 'Proved' }, { kind: 'Stale' }, 'Proved + Stale'],
          [{ kind: 'Failed' }, { kind: 'Current' }, 'Failed + Current'],
          [{ kind: 'Unknown', reason: { kind: 'OutOfFuel' } }, { kind: 'Current' }, 'OutOfFuel'],
          [{ kind: 'Unknown', reason: { kind: 'Timeout' } }, { kind: 'Current' }, 'Timeout'],
          [{ kind: 'Unknown', reason: { kind: 'Hole' } }, { kind: 'Current' }, 'Hole'],
          [
            { kind: 'Unknown', reason: { kind: 'AxiomDependency' } },
            { kind: 'Current' },
            'AxiomDependency',
          ],
          [{ kind: 'Proved' }, { kind: 'Running' }, 'Running'],
        ];
      for (const [verdict, freshness, label] of nonProvedPermutations) {
        mounted.ui.store.workspaceReport.value = {
          generation: 2,
          verdict,
          freshness,
          proved_count: 0,
          failed_count: verdict.kind === 'Failed' ? 1 : 0,
          unknown_count: verdict.kind === 'Unknown' ? 1 : 0,
          stale_count: freshness.kind === 'Stale' ? 1 : 0,
          coverage: [],
          files: [
            makeFileReport(fsProof, 'muro', verdict, freshness),
            makeFileReport(csProof, 'lean', { kind: 'Failed' }, { kind: 'Current' }),
          ],
        };
        assert.strictEqual(
          mounted.ui.explorer.getChildren().length,
          2,
          `${label}: Proof Explorer groups both verifiers`,
        );
        const badge = mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(fsProof));
        assert.ok(badge?.badge, `${label}: file receives a decoration badge`);
        assert.notStrictEqual(
          badge.badge,
          provedCurrentBadge.badge,
          `${label} must NEVER wear the Proved+Current badge ([VERIFY-INVARIANTS-SOUNDNESS])`,
        );
      }

      // Interaction 4: proof document sync, CodeLens/CodeAction remapping, and target_language honouring.
      assert.ok(
        DOCUMENT_SELECTOR.some(
          (entry) => entry.pattern?.includes('muro') && entry.pattern.includes('lean'),
        ),
        'DOCUMENT_SELECTOR syncs .muro and .lean proof files to the host',
      );
      assert.strictEqual(
        remapVerifyCommand({
          title: 'Proved',
          command: 'sharplsp.lspVerify.verifyFile',
          arguments: [{ file_path: fsProof }],
        })?.command,
        CMD_VERIFY_FILE,
      );
      assert.strictEqual(
        remapVerifyCommand({
          title: 'Generate F# tests',
          command: 'sharplsp.lspVerify.generateTests',
          arguments: [{ file_path: fsProof, target_language: { kind: 'FSharp' } }],
        })?.command,
        CMD_VERIFY_GENERATE_TESTS,
      );
      assert.strictEqual(
        remapVerifyCommand({ title: 'Other', command: 'sharplsp.build' })?.command,
        'sharplsp.build',
        'non-verify commands pass through untouched',
      );
      assert.deepStrictEqual(
        resolveTargetLanguage({ file_path: fsProof, target_language: { kind: 'FSharp' } }),
        { kind: 'FSharp' },
      );
      assert.deepStrictEqual(
        resolveTargetLanguage({ file_path: fsProof, target_language: { kind: 'CSharp' } }),
        { kind: 'CSharp' },
      );
      assert.strictEqual(resolveTargetLanguage({ file_path: fsProof }), undefined);
      assert.strictEqual(
        resolveTargetLanguage({ file_path: fsProof, target_language: { kind: 'Bogus' } }),
        undefined,
      );

      // Interaction 5: end-to-end VS Code command invocations (detectTools, verifyFile, generateTests error paths).
      const prompts = installUiStubs();
      try {
        await vscode.commands.executeCommand(CMD_VERIFY_DETECT_TOOLS);
        assert.ok(
          prompts.log.infoMessages.some((msg) => msg.includes('muro') && msg.includes('lean')),
          'sharplsp.verify.detectTools reports muro and lean status to the user',
        );
        await vscode.commands.executeCommand(CMD_VERIFY_GENERATE_TESTS, leanFile);
        assert.ok(
          prompts.log.infoMessages.some((msg) => msg.includes('.muro')),
          'sharplsp.verify.generateTests refuses a non-.muro file with guidance',
        );
        await vscode.commands.executeCommand(CMD_VERIFY_WORKSPACE);
        assert.strictEqual(
          prompts.log.errorMessages.length,
          0,
          'sharplsp.verify.workspace succeeds cleanly without error toasts',
        );
      } finally {
        prompts.restore();
      }

      // Interaction 6: detaching/resetting clears Proof Explorer rows and badges cleanly.
      mounted.ui.store.reset();
      assert.deepStrictEqual(mounted.ui.explorer.getChildren(), []);
      assert.strictEqual(
        mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(fsProof)),
        undefined,
      );
    } finally {
      mounted.ui.store.reset();
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  });
});
