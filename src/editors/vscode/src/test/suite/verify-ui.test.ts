/**
 * E2E verification of `@nimblesite/lsp-profiler-ui`'s `verify` UI mounted on
 * SharpLsp: Proof Explorer view, reactive FileDecorationProvider badges,
 * command registration/localization, and live `verify.store` updates for F# and
 * C# proof reports.
 * Covers [VERIFY-UI-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS], [VERIFY-TESTING].
 */
import * as assert from 'node:assert/strict';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { DOCUMENT_SELECTOR } from '../../client.js';
import {
  CMD_VERIFY_ADD,
  CMD_VERIFY_DETECT_TOOLS,
  CMD_VERIFY_FILE,
  CMD_VERIFY_GENERATE_TESTS,
  CMD_VERIFY_WORKSPACE,
} from '../../constants.js';
import type { SharpLspExtensionApi } from '../../extension.js';
import { remapVerifyCommand } from '../../verify-host.js';
import { assertReachableCommand } from './extension-manifest-kit';
import { EXTENSION_ID } from './test-helpers';

suite('Formal verification UI — Proof Explorer, badges, and commands', () => {
  test('mounts @nimblesite/lsp-profiler-ui verify UI, reacts to proof reports, and declares all commands', async () => {
    const ext = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
    assert.ok(ext !== undefined, 'SharpLsp extension must be installed');
    const api = await ext.activate();

    // Interaction 1: every contributed formal-verification command is registered & localized.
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
    }

    // Interaction 2: mounted Proof Explorer and FileDecorationProvider react to a workspace report.
    const mounted = api.verify;
    assert.ok(mounted !== undefined, 'activate() mounts verify UI');
    const fsProof = vscode.Uri.file(
      path.join(os.tmpdir(), 'slsp-verify-ui', 'Ledger.Fs', 'proofs', 'Ledger.muro'),
    ).fsPath;
    const csProof = vscode.Uri.file(
      path.join(os.tmpdir(), 'slsp-verify-ui', 'Ledger.Cs', 'proofs', 'Clamp.lean'),
    ).fsPath;
    try {
      mounted.ui.store.workspaceReport.value = {
        generation: 1,
        verdict: { kind: 'Failed' },
        freshness: { kind: 'Stale' },
        proved_count: 1,
        failed_count: 1,
        unknown_count: 0,
        stale_count: 1,
        coverage: [],
        files: [
          {
            file_path: fsProof,
            verifier_id: 'muro',
            generation: 1,
            verdict: { kind: 'Proved' },
            freshness: { kind: 'Current' },
            duration_ms: 12,
            diagnostics: [],
            artifacts: [],
            witnesses: [],
            obligations: [
              {
                id: 'ledger-ok',
                name: 'ledger-ok',
                verifier_id: 'muro',
                kind: { kind: 'Evidence' },
                verdict: { kind: 'Proved' },
                freshness: { kind: 'Current' },
                file_path: fsProof,
                range: { start_line: 0, start_col: 0, end_line: 0, end_col: 10 },
                axioms: [],
                has_hole: false,
                parties: [],
              },
            ],
          },
          {
            file_path: csProof,
            verifier_id: 'lean',
            generation: 2,
            verdict: { kind: 'Failed' },
            freshness: { kind: 'Stale' },
            duration_ms: 25,
            diagnostics: [],
            artifacts: [],
            witnesses: [],
            obligations: [
              {
                id: 'clamp_within',
                name: 'clamp_within',
                verifier_id: 'lean',
                kind: { kind: 'Theorem' },
                verdict: { kind: 'Failed' },
                freshness: { kind: 'Stale' },
                file_path: csProof,
                range: { start_line: 4, start_col: 0, end_line: 4, end_col: 20 },
                axioms: [],
                has_hole: false,
                parties: [],
              },
            ],
          },
        ],
      };

      const roots = mounted.ui.explorer.getChildren();
      assert.strictEqual(roots.length, 2, 'Proof Explorer groups F# Muro and C# Lean verifiers');
      const muroBadge = mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(fsProof));
      assert.ok(muroBadge?.badge, 'Proved Muro file receives a live file badge');
      const leanBadge = mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(csProof));
      assert.ok(leanBadge?.badge, 'Stale/failed Lean file receives a live file badge');

      // Interaction 3: resetting the store clears Proof Explorer rows and badges cleanly.
      mounted.ui.store.reset();
      assert.deepStrictEqual(mounted.ui.explorer.getChildren(), []);
      assert.strictEqual(
        mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(fsProof)),
        undefined,
      );

      // Interaction 4: proof files sync to the host and CodeLens/CodeAction commands remap cleanly.
      assert.ok(
        DOCUMENT_SELECTOR.some(
          (entry) => entry.pattern?.includes('muro') && entry.pattern.includes('lean'),
        ),
        'DOCUMENT_SELECTOR must sync .muro and .lean proof files to the LSP host',
      );
      const lensCmd = remapVerifyCommand({
        title: 'Proved',
        command: 'sharplsp.lspVerify.verifyFile',
        arguments: [{ file_path: fsProof }],
      });
      assert.strictEqual(lensCmd?.command, CMD_VERIFY_FILE);
      const genCmd = remapVerifyCommand({
        title: 'Generate tests from proof',
        command: 'sharplsp.lspVerify.generateTests',
        arguments: [{ file_path: fsProof }],
      });
      assert.strictEqual(genCmd?.command, CMD_VERIFY_GENERATE_TESTS);
    } finally {
      mounted.ui.store.reset();
    }
  });
});
