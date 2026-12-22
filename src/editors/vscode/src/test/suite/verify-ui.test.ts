/**
 * End-to-end verification of `@nimblesite/lsp-profiler-ui`'s `verify` UI and
 * generic `VerifyHost` LSP wiring on SharpLsp: stripped toolbar & command
 * manifest (no superfluous `detectTools`), live Rust host `sharplsp.lspVerify.*`
 * round-trips, capability-driven `canVerify`/`canGenerateTests` context keys,
 * driving Proof Explorer + badges + globs with an UNKNOWN proof system,
 * soundness across verdict × freshness permutations, CodeLens/CodeAction
 * command remapping + `target_language`, and store reset on stop.
 * Covers [VERIFY-UI-EXPLORER], [VERIFY-UI-DECORATIONS], [VERIFY-UI-STATUS],
 * [VERIFY-GENERIC-OPEN], [VERIFY-GENERIC-CAPABILITIES], [VERIFY-ARCHITECTURE-LSP],
 * [VERIFY-INVARIANTS-SOUNDNESS], [VERIFY-TESTING].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { type LanguageClient, State } from 'vscode-languageclient/node';
import { verify } from '@nimblesite/lsp-profiler-ui';
import { App } from '../../app.js';
import { Signal } from '../../signals.js';
import {
  CMD_VERIFY_ADD,
  CMD_VERIFY_FILE,
  CMD_VERIFY_GENERATE_TESTS,
  CMD_VERIFY_OPEN_PROOF,
  CMD_VERIFY_WORKSPACE,
  CONTEXT_VERIFY_HAS_PROOFS,
  VIEW_VERIFY_EXPLORER,
} from '../../constants.js';
import type { SharpLspExtensionApi } from '../../extension.js';
import {
  buildProofFileGlob,
  proofDocumentFilters,
  verifierMatchesFile,
} from '../../proof-files.js';
import { ExplorerNode, NodeType } from '../../tree-nodes.js';
import { buildNonSymbolTooltip } from '../../tree-tooltip.js';
import {
  activeVerifyActions,
  projectNameForFile,
  generatedFile,
  resolveTargetLanguage,
} from '../../verify-host.js';
import { remapVerifyCommand, wireProofDocumentBridge } from '../../verify-document-bridge.js';
import { activeLspClient } from './context-menu-kit';
import { assertReachableCommand } from './extension-manifest-kit';
import { authoredPackageJson } from './run-debug-kit';
import { EXTENSION_ID, pollUntilResult, removeDirRecursive } from './test-helpers';
import { LSP_RESPONSE_MS } from './test-timeouts';
import { installUiStubs } from './ui-stubs';

const POLL_MS = 10_000;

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

/** A server that answers lens requests with `verdict` for whatever system asked it. */
function lensServer(verdict: () => string | undefined): {
  readonly client: LanguageClient;
  readonly asked: () => number;
} {
  let asked = 0;
  const range = new vscode.Range(0, 0, 0, 0);
  const client = {
    state: State.Running,
    sendNotification: async () => undefined,
    sendRequest: async () => {
      asked += 1;
      const title = verdict();
      return title === undefined ? [] : [{ title }];
    },
    code2ProtocolConverter: {
      asOpenTextDocumentParams: () => ({}),
      asCloseTextDocumentParams: () => ({}),
      asCodeLensParams: () => ({}),
      asTextDocumentIdentifier: () => ({}),
      asRange: () => ({}),
    },
    protocol2CodeConverter: {
      asCodeLenses: async (raw: { title: string }[]) =>
        raw.map(({ title }) => new vscode.CodeLens(range, { title, command: 'zproof.none' })),
      asCodeActionResult: async () => [],
    },
  } as unknown as LanguageClient;
  return { client, asked: () => asked };
}

suite('Formal verification UI — generic host, stripped toolbar, unknown system & soundness', () => {
  test('an open proof asks for its verdicts again when a slow check ends, and only then', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-proof-lens-'));
    const app = new App();
    const report = new Signal<verify.Wire.VerificationWorkspaceReport | undefined>(undefined);
    let verdict: string | undefined;
    const { client, asked } = lensServer(() => verdict);
    app.client.value = client;
    app.verifiers.value = [
      { id: 'slow', display_name: 'Slow', extensions: ['.slowproof'], manifest_files: [] },
    ] as unknown as verify.Wire.VerifierInfo[];
    const bridge = wireProofDocumentBridge(app, report);
    const askedAfter = async (change: () => void): Promise<number> => {
      const before = asked();
      change();
      await pollUntilResult(
        async () => asked(),
        (now) => now > before,
        POLL_MS,
      );
      return asked() - before;
    };
    const publish = (generation: number): void => {
      report.value = { generation } as unknown as verify.Wire.VerificationWorkspaceReport;
    };
    try {
      const file = path.join(root, 'A.slowproof');
      fs.writeFileSync(file, 'theorem a\n', 'utf8');
      const document = await vscode.workspace.openTextDocument(file);
      const shown = await askedAfter(() => void vscode.window.showTextDocument(document));
      assert.ok(shown > 0, 'opening the proof asks once, before its check has ended');

      for (const [generation, title] of ['✓ Proved', '✗ Failed', '◌ Code changed'].entries()) {
        verdict = title;
        const again = await askedAfter(() => {
          publish(generation);
        });
        assert.ok(again > 0, `${title} is asked for without anyone touching the editor`);
        const lenses = await vscode.commands.executeCommand<vscode.CodeLens[]>(
          'vscode.executeCodeLensProvider',
          document.uri,
        );
        assert.deepStrictEqual(
          lenses.map((lens) => lens.command?.title),
          [title],
        );
      }

      bridge.dispose();
      const settled = asked();
      publish(9);
      await new Promise((resolve) => setTimeout(resolve, 500));
      assert.strictEqual(asked(), settled, 'a bridge that is gone asks nothing');
    } finally {
      bridge.dispose();
      await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      removeDirRecursive(root);
    }
  });

  test('mounts verify UI, strips superfluous UI, drives an unknown system, and enforces soundness', async function () {
    this.timeout(LSP_RESPONSE_MS * 3);
    const ext = vscode.extensions.getExtension<SharpLspExtensionApi>(EXTENSION_ID);
    assert.ok(ext !== undefined, 'SharpLsp extension must be installed');
    const api = await ext.activate();
    const mounted = api.verify;
    assert.ok(mounted !== undefined, 'activate() mounts verify UI');

    // Interaction 1: Proof Explorer toolbar has ONLY Verify All & Add a Guarantee (no detectTools).
    const palette = await vscode.commands.getCommands(true);
    for (const command of [
      CMD_VERIFY_ADD,
      CMD_VERIFY_FILE,
      CMD_VERIFY_WORKSPACE,
      CMD_VERIFY_GENERATE_TESTS,
    ]) {
      const entry = assertReachableCommand(command, palette);
      assert.ok(entry.title && entry.title.length > 0, `${command} has a localized title`);
      assert.strictEqual(entry.category, 'SharpLsp', `${command} sits in SharpLsp category`);
    }
    assert.ok(
      !palette.includes('sharplsp.verify.detectTools'),
      'superfluous sharplsp.verify.detectTools command is removed',
    );
    const pkg = authoredPackageJson();
    const viewTitle =
      (
        pkg.contributes?.menus as
          | Record<string, readonly { readonly command: string; readonly when?: string }[]>
          | undefined
      )?.['view/title'] ?? [];
    const explorerToolbar = viewTitle
      .filter((entry) => entry.when?.includes(`view == ${VIEW_VERIFY_EXPLORER}`) === true)
      .map((entry) => ({ command: entry.command, when: entry.when }));
    assert.deepStrictEqual(
      explorerToolbar,
      [
        {
          command: CMD_VERIFY_WORKSPACE,
          when: `view == ${VIEW_VERIFY_EXPLORER} && ${CONTEXT_VERIFY_HAS_PROOFS}`,
        },
        {
          command: CMD_VERIFY_ADD,
          when: `view == ${VIEW_VERIFY_EXPLORER}`,
        },
      ],
      'Proof Explorer toolbar has ONLY Verify All (when proofs exist) and Add a Guarantee ([VERIFY-UI-EXPLORER])',
    );
    const views =
      (pkg.contributes?.views as Record<string, readonly { readonly id: string }[]> | undefined)?.[
        'sharplsp-explorer'
      ] ?? [];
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
    assert.deepStrictEqual(
      ids,
      ['lean', 'leantesting', 'muro', 'osprey'],
      'host advertises Lean 4, LeanTesting, Muro, and Osprey strictly A–Z ([VERIFY-GENERIC-NEUTRAL])',
    );
    const muroCap = caps.verifiers.find((v) => v.id === 'muro');
    assert.strictEqual(muroCap?.capabilities.code_generation, true);
    assert.strictEqual(muroCap?.capabilities.batch_check, true);
    const leanCap = caps.verifiers.find((v) => v.id === 'lean');
    assert.strictEqual(leanCap?.capabilities.axiom_audit, true);

    // Interaction 3: an UNKNOWN proof system drives globs, filters, context actions, explorer & badges with zero editor changes.
    const unknownVerifier: verify.Wire.VerifierInfo = {
      id: 'zproof',
      display_name: 'ZProof',
      summary: 'Unknown third-party proof checker',
      extensions: ['.zpf'],
      manifest_files: ['zproof.toml'],
      capabilities: {
        batch_check: true,
        counterexamples: false,
        code_generation: true,
        code_bridge: false,
        axiom_audit: true,
      },
      available: true,
      install_hint: 'cargo install zproof',
      homepage: 'https://example.invalid/zproof',
      enabled: true,
    };
    const readOnlyUnknown: verify.Wire.VerifierInfo = {
      ...unknownVerifier,
      id: 'qcheck',
      display_name: 'QCheck',
      extensions: ['.qck'],
      manifest_files: [],
      capabilities: { ...unknownVerifier.capabilities, code_generation: false },
    };
    const customList = [unknownVerifier, readOnlyUnknown];
    const generator = {
      ...unknownVerifier,
      capabilities: { ...unknownVerifier.capabilities, batch_check: false },
    };
    assert.deepStrictEqual(activeVerifyActions('/w/proofs/Law.zpf', [generator]), {
      canVerify: false,
      canGenerateTests: true,
    });
    assert.deepStrictEqual(activeVerifyActions('/w/zproof.toml', [generator]), {
      canVerify: false,
      canGenerateTests: true,
    });
    assert.strictEqual(buildProofFileGlob(customList), '**/{*.qck,*.zpf,zproof.toml}');
    assert.strictEqual(proofDocumentFilters(customList).length, 1);
    assert.strictEqual(verifierMatchesFile(unknownVerifier, '/w/proofs/Law.zpf'), true);
    assert.strictEqual(verifierMatchesFile(unknownVerifier, '/w/zproof.toml'), true);
    assert.deepStrictEqual(activeVerifyActions('/w/proofs/Law.zpf', customList), {
      canVerify: true,
      canGenerateTests: true,
    });
    assert.deepStrictEqual(activeVerifyActions('/w/proofs/Check.qck', customList), {
      canVerify: true,
      canGenerateTests: false,
    });
    assert.deepStrictEqual(activeVerifyActions('/w/Program.cs', customList), {
      canVerify: false,
      canGenerateTests: false,
    });

    const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-verify-live-'));
    try {
      const muroFile = path.join(tmpRoot, 'proofs', 'Ledger.muro');
      const leanFile = path.join(tmpRoot, 'proofs', 'Clamp.lean');
      const unknownFile = path.join(tmpRoot, 'proofs', 'Spec.zpf');
      fs.mkdirSync(path.dirname(muroFile), { recursive: true });
      fs.writeFileSync(muroFile, 'def ok : evidence {1 ≡ 1 : Nat} := refl\n', 'utf8');
      fs.writeFileSync(leanFile, 'theorem ok : 1 = 1 := rfl\n', 'utf8');
      fs.writeFileSync(unknownFile, 'theorem custom_ok : true\n', 'utf8');

      // Interaction 4: soundness across verdict × freshness permutations (including the UNKNOWN system).
      const fsProof = vscode.Uri.file(muroFile).fsPath;
      const csProof = vscode.Uri.file(leanFile).fsPath;
      const customProof = vscode.Uri.file(unknownFile).fsPath;
      checkProjectGrouping(tmpRoot, customList);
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
          files: [makeFileReport(customProof, 'zproof', { kind: 'Proved' }, { kind: 'Current' })],
        };
        assert.strictEqual(
          mounted.ui.explorer.getChildren().length,
          1,
          'Proof Explorer renders the unknown verifier without editor changes',
        );
        return mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(customProof));
      })();
      assert.ok(provedCurrentBadge?.badge, 'Proved + Current gets a badge for unknown verifier');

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
            makeFileReport(customProof, 'zproof', verdict, freshness),
          ],
        };
        const roots = mounted.ui.explorer.getChildren();
        assert.strictEqual(roots.length, 1, label);
        assert.strictEqual(roots[0]?.kind, 'unlinked', label);
        const rows = mounted.ui.explorer.getChildren(roots[0]);
        assert.strictEqual(rows.length, 3, label);
        assert.ok(
          rows.every((node) => node.kind === 'obligation'),
          label,
        );
        const badge = mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(customProof));
        assert.ok(badge?.badge, `${label}: file receives a decoration badge`);
        assert.notStrictEqual(
          badge.badge,
          provedCurrentBadge.badge,
          `${label} must NEVER wear the Proved+Current badge ([VERIFY-INVARIANTS-SOUNDNESS])`,
        );
      }

      // Interaction 5: CodeLens/CodeAction remapping, target_language, and generic ProofFolder/ProofFile tooltips.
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
      assert.ok(
        generatedFile({ artifacts: [{ file_path: fsProof }] }).endsWith(path.basename(fsProof)),
        'the message names the file the host wrote',
      );
      for (const nothing of [undefined, null, {}, { artifacts: [] }, { artifacts: [{}] }]) {
        assert.strictEqual(generatedFile(nothing), '');
      }
      const proofFileNode = new ExplorerNode(
        'Spec.zpf',
        NodeType.ProofFile,
        vscode.TreeItemCollapsibleState.None,
      );
      proofFileNode.sortName = 'Spec.zpf';
      const proofFolderNode = new ExplorerNode(
        'Proofs',
        NodeType.ProofFolder,
        vscode.TreeItemCollapsibleState.Collapsed,
      );
      proofFolderNode.children = [proofFileNode];
      assert.match(buildNonSymbolTooltip(api.app, proofFolderNode)?.value ?? '', /1 file\(s\)/);
      assert.match(buildNonSymbolTooltip(api.app, proofFileNode)?.value ?? '', /Spec\.zpf/);

      // Interaction 6: end-to-end command invocations (capability-driven generateTests refusal, verifyWorkspace).
      const prompts = installUiStubs();
      try {
        await vscode.commands.executeCommand(CMD_VERIFY_GENERATE_TESTS, leanFile);
        assert.ok(
          prompts.log.infoMessages.some((msg) => msg.includes('supports test generation')),
          'sharplsp.verify.generateTests refuses a file whose verifier lacks code_generation',
        );
        await vscode.commands.executeCommand(CMD_VERIFY_WORKSPACE);
        assert.strictEqual(
          prompts.log.errorMessages.length,
          0,
          'sharplsp.verify.workspace succeeds cleanly without error toasts',
        );
        // Bridged C#/F# CodeLens command opens the proof beside at the 0-based line (not in palette).
        const multiLineProof = path.join(tmpRoot, 'proofs', 'Multi.zpf');
        fs.writeFileSync(multiLineProof, '-- line 0\n-- line 1\ntheorem target : true\n', 'utf8');
        await vscode.commands.executeCommand(CMD_VERIFY_OPEN_PROOF, {
          file_path: multiLineProof,
          line: 2,
        });
        assert.strictEqual(
          vscode.window.activeTextEditor?.document.uri.fsPath,
          vscode.Uri.file(multiLineProof).fsPath,
        );
        assert.strictEqual(vscode.window.activeTextEditor?.selection.active.line, 2);
        await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      } finally {
        prompts.restore();
      }

      // Interaction 7: detaching/resetting clears Proof Explorer rows and badges cleanly.
      mounted.ui.store.reset();
      assert.deepStrictEqual(mounted.ui.explorer.getChildren(), []);
      assert.strictEqual(
        mounted.ui.decorations.provideFileDecoration(vscode.Uri.file(customProof)),
        undefined,
      );
    } finally {
      mounted.ui.store.reset();
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  });
});

/** [VERIFY-GENERIC-CODE] Reproject the same report when the solution and metadata arrive. */
function checkProjectGrouping(root: string, systems: readonly verify.Wire.VerifierInfo[]): void {
  const app = new App();
  const store = verify.createVerifyStore({
    verifiers: app.verifiers,
    projectOf: (file) => projectNameForFile(app, file),
  });
  const explorer = new verify.ProofExplorerProvider(store);
  try {
    checkLinkedRows(root, systems, app, store, explorer);
  } finally {
    explorer.dispose();
    store.reset();
  }
}

function checkLinkedRows(
  root: string,
  systems: readonly verify.Wire.VerifierInfo[],
  app: App,
  store: verify.VerifyStore,
  explorer: verify.ProofExplorerProvider,
): void {
  const projects = ['Core.fsproj', 'proofs/Api.csproj'].map((name) => {
    const file = path.join(root, name);
    fs.writeFileSync(file, '<Project Sdk="Microsoft.NET.Sdk" />');
    return { name: path.parse(name).name, path: file, symbols: [] };
  });
  const files = systems.flatMap((system) =>
    projects.map((project) => linkedReport(project.path, system.id)),
  );
  store.applyReport({
    generation: 1,
    verdict: { kind: 'Proved' },
    freshness: { kind: 'Current' },
    proved_count: files.length,
    unknown_count: 0,
    stale_count: 0,
    failed_count: 0,
    files,
    coverage: [],
  });
  const labels = () => explorer.getChildren().map((node) => explorer.getTreeItem(node).label);
  assert.deepStrictEqual(labels(), ['Outside a project']);
  app.symbolsState.value = { kind: 'loaded', response: { projects } };
  assert.deepStrictEqual(labels(), ['Api', 'Core']);
  app.verifiers.value = systems;
  for (const project of explorer.getChildren()) {
    const methods = explorer.getChildren(project);
    assert.strictEqual(methods.length, 1);
    const items = explorer.getChildren(methods[0]).map((node) => explorer.getTreeItem(node));
    assert.deepStrictEqual(
      items.map((item) => item.description),
      systems.map((s) => s.display_name),
    );
    assert.ok(items.every((item) => item.command?.command === 'vscode.open'));
  }
}

function linkedReport(project: string, id: string): verify.Wire.VerificationFileReport {
  const isFs = project.endsWith('.fsproj');
  const source = path.join(path.dirname(project), isFs ? 'Limits.fs' : 'Limits.cs');
  const file = makeFileReport(
    path.join(path.dirname(project), id),
    id,
    { kind: 'Proved' },
    { kind: 'Current' },
  );
  const row = file.obligations[0];
  assert.ok(row);
  const bridge: verify.Wire.CodeBridgeLink = {
    source_file: source,
    source_range: row.range,
    symbol_name: 'Limits.keep',
    source_language: { kind: isFs ? 'FSharp' : 'CSharp' },
    proof_file: row.file_path,
    proof_range: row.range,
    theorem_name: row.name,
    drifted: false,
    revision_matches: true,
  };
  return { ...file, obligations: [{ ...row, bridge }] };
}
