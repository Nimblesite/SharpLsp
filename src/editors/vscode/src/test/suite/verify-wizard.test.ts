/**
 * Generic "Add a Guarantee" wizard (`sharplsp.verify.add`): F#-first target
 * ordering, neutral alphabetical single-pick list driven strictly by host
 * `VerifierInfo`, host-owned `sharplsp/verify/add` request, non-executing
 * Set Up action for missing tools, and driving the entire wizard with an
 * UNKNOWN proof system with zero editor changes.
 * Covers [VERIFY-UI-WIZARD], [VERIFY-GENERIC-NO-IDS], [VERIFY-GENERIC-NEUTRAL],
 * [VERIFY-GENERIC-OPEN], [VERIFY-INVARIANTS-SAFETY], [VERIFY-TESTING].
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import type { LanguageClient } from 'vscode-languageclient/node';
import type { verify } from '@nimblesite/lsp-profiler-ui';
import { App } from '../../app.js';
import { CMD_VERIFY_ADD } from '../../constants.js';
import { fetchVerifierCapabilities, openProof } from '../../proof-files.js';
import {
  type AddVerificationResult,
  buildVerifierPickItems,
  discoverWizardTargets,
  offerVerifierSetup,
  runAddVerificationWizard,
} from '../../verify-wizard.js';
import { liveApp } from './app-kit';
import { assertReachableCommand } from './extension-manifest-kit';
import { removeDirRecursive, requireWorkspaceRoot } from './test-helpers';
import { DOTNET_CLI_MS } from './test-timeouts';
import { installUiStubs, type PromptLog } from './ui-stubs';

function makeVerifier(
  id: string,
  displayName: string,
  available: boolean,
  installHint: string,
  overrides?: Partial<verify.Wire.VerifierInfo>,
): verify.Wire.VerifierInfo {
  return {
    id,
    display_name: displayName,
    summary: `${displayName} formal guarantees`,
    extensions: [`.${id}`],
    manifest_files: [`${id}.toml`],
    capabilities: {
      batch_check: true,
      counterexamples: false,
      code_generation: false,
      code_bridge: false,
      axiom_audit: false,
    },
    available,
    install_hint: installHint,
    homepage: `https://example.invalid/${id}`,
    enabled: false,
    ...overrides,
  };
}

suite('Add a Guarantee wizard — F# first, neutral single-pick, host-owned scaffolding', () => {
  test('sharplsp.verify.add is contributed and registered with localized title', async () => {
    const palette = await vscode.commands.getCommands(true);
    assertReachableCommand(CMD_VERIFY_ADD, palette);
  });

  test('orders F# projects first and sorts host verifiers alphabetically with nothing preselected', () => {
    const targets = discoverWizardTargets([
      '/w/App.Cs/App.Cs.csproj',
      '/w/Core.Fs/Core.Fs.fsproj',
      '/w/Alpha.Fs/Alpha.Fs.fsproj',
    ]);
    assert.deepStrictEqual(
      targets.map((t) => [t.label, t.kind]),
      [
        ['Alpha.Fs', 'fsharp'],
        ['Core.Fs', 'fsharp'],
        ['App.Cs', 'csharp'],
      ],
      'F# projects must appear first, then C# projects',
    );

    // Deliberately unsorted input including an unknown proof system ("ZetaProof").
    const items = buildVerifierPickItems([
      makeVerifier('zeta', 'ZetaProof', false, 'cargo install zeta'),
      makeVerifier('muro', 'Muro', true, 'mix escript.install hex muro 0.28.23'),
      makeVerifier('osprey', 'Osprey', true, 'brew install osprey'),
      makeVerifier('lean', 'Lean 4', false, 'https://lean-lang.org/install/'),
      makeVerifier('leantesting', 'LeanTesting', true, 'dotnet tool install -g leantesting'),
    ]);
    assert.deepStrictEqual(
      items.map((item) => item.label),
      ['Lean 4', 'LeanTesting', 'Muro', 'Osprey', 'ZetaProof'],
      'verifiers are sorted strictly A-Z by display_name ([VERIFY-GENERIC-NEUTRAL])',
    );
    assert.ok(
      items.every((item) => item.picked === false),
      'no verifier is ever preselected ([VERIFY-GENERIC-NEUTRAL])',
    );
    assert.strictEqual(items[0]?.description, '$(tools) Set up');
    assert.strictEqual(items[1]?.description, '$(check) Installed');
    assert.strictEqual(items[4]?.description, '$(tools) Set up');
  });

  test('proofs share one column beside the code, however many are opened from wherever', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-proof-column-'));
    const write = (name: string, text: string): string => {
      const file = path.join(root, name);
      fs.writeFileSync(file, text, 'utf8');
      return file;
    };
    const columns = (): string[][] =>
      vscode.window.tabGroups.all.map(({ tabs }) => tabs.map(({ label }) => label));
    try {
      await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      const app = new App();
      app.verifiers.value = [
        makeVerifier('zpf', 'ZProof', true, ''),
        makeVerifier('acorn', 'Acorn', true, ''),
      ];
      const code = await vscode.workspace.openTextDocument(write('Code.fs', 'module Code\n'));
      await vscode.window.showTextDocument(code, vscode.ViewColumn.One);

      await openProof(app, write('A.zpf', 'one\ntwo\nthree\n'), 1);
      assert.deepStrictEqual(columns(), [['Code.fs'], ['A.zpf']], 'beside the code');
      assert.strictEqual(vscode.window.activeTextEditor?.selection.active.line, 1);

      // The proof has the focus now: the next one, of another system, joins it.
      await openProof(app, write('B.acorn', ''), 99);
      assert.strictEqual(columns().length, 2, 'no third column');
      assert.strictEqual(
        vscode.window.activeTextEditor?.document.uri.fsPath.endsWith('B.acorn'),
        true,
      );
      assert.strictEqual(vscode.window.activeTextEditor.viewColumn, vscode.ViewColumn.Two);
      assert.strictEqual(vscode.window.activeTextEditor.selection.active.line, 0, 'clamped');

      // From the code again, and with the code's own column holding no proof.
      await vscode.window.showTextDocument(code, vscode.ViewColumn.One);
      await openProof(app, path.join(root, 'A.zpf'));
      assert.strictEqual(columns().length, 2);
      assert.strictEqual(vscode.window.activeTextEditor.viewColumn, vscode.ViewColumn.Two);
      assert.deepStrictEqual(columns()[0], ['Code.fs'], 'the code stays where it is');
    } finally {
      await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      removeDirRecursive(root);
    }
  });

  test('drives the full wizard with an UNKNOWN proof system via sharplsp/verify/add and non-executing Set Up', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-verify-wiz-'));
    const origCreateTerminal = vscode.window.createTerminal;
    try {
      const fsDir = path.join(root, 'Ledger.Fs');
      fs.mkdirSync(fsDir, { recursive: true });
      const fsProj = path.join(fsDir, 'Ledger.Fs.fsproj');
      fs.writeFileSync(fsProj, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');
      const starterPath = path.join(fsDir, 'proofs', 'LedgerFs.zpf');
      fs.mkdirSync(path.dirname(starterPath), { recursive: true });
      fs.writeFileSync(starterPath, '// unknown system starter proof\n', 'utf8');

      const unknownInstalled = makeVerifier('zproof', 'ZProof', true, 'zproof-install', {
        extensions: ['.zpf'],
        manifest_files: ['zproof.toml'],
      });
      const unknownMissing = makeVerifier('acorn', 'Acorn', false, 'cargo install acorn-prover', {
        extensions: ['.acorn'],
        manifest_files: ['acorn.toml'],
      });

      const recordedRequests: { method: string; params: unknown }[] = [];
      const fakeClient = {
        sendRequest: async (method: string, params: unknown): Promise<unknown> => {
          recordedRequests.push({ method, params });
          if (method === 'workspace/executeCommand') {
            return { verifiers: [unknownInstalled, unknownMissing] };
          }
          if (method === 'sharplsp/verify/add') {
            const response: AddVerificationResult = {
              verifyFile: starterPath,
              openFile: starterPath,
              created: [starterPath],
            };
            return response;
          }
          throw new Error(`unexpected request: ${method}`);
        },
      } as unknown as LanguageClient;

      // Interaction 1: installed unknown system -> single-pick, no checkboxes, calls sharplsp/verify/add & opens file.
      const app = new App();
      app.client.value = fakeClient;
      const stubsInstalled = installUiStubs();
      stubsInstalled.queuePick('ZProof');
      try {
        const opened = await runAddVerificationWizard(app, { projectFilePath: fsProj } as never);
        assert.strictEqual(opened, starterPath);
        assert.strictEqual(stubsInstalled.log.quickPickItems.length, 1);
        assert.strictEqual(
          stubsInstalled.log.quickPickOptions[0]?.canPickMany,
          undefined,
          'wizard uses a single-pick list, never multi-select checkboxes',
        );
        assert.strictEqual(
          stubsInstalled.log.quickPickOptions[0]?.title,
          'Add a Guarantee to Ledger.Fs',
        );
        const addCall = recordedRequests.find((r) => r.method === 'sharplsp/verify/add');
        // The temporary project lives outside the editor workspace.
        assert.deepStrictEqual(addCall?.params, {
          workspaceRoot: requireWorkspaceRoot(),
          projectPath: fsProj,
          verifier: 'zproof',
        });
        assert.strictEqual(
          vscode.window.activeTextEditor?.document.uri.fsPath,
          vscode.Uri.file(starterPath).fsPath,
          'the proof itself is the confirmation',
        );
        assert.deepStrictEqual(stubsInstalled.log.infoMessages, [], 'and nothing pops up');
        assert.deepStrictEqual(stubsInstalled.log.errorMessages, []);
      } finally {
        stubsInstalled.restore();
      }

      // The new proof is checked at once, and a check that fails is told, never swallowed.
      const checked: string[] = [];
      app.verifyUi.value = {
        ui: {
          verifyFile: async (file: string): Promise<unknown> => {
            checked.push(file);
            throw new Error('no verifier handles it');
          },
        },
      } as never;
      const stubsFailing = installUiStubs();
      stubsFailing.queuePick('ZProof');
      try {
        const opened = await runAddVerificationWizard(app, { projectFilePath: fsProj } as never);
        assert.strictEqual(opened, starterPath, 'the proof is still opened');
        assert.deepStrictEqual(checked, [starterPath]);
        assert.deepStrictEqual(stubsFailing.log.errorMessages, [
          'ZProof could not check the new proof: no verifier handles it',
        ]);
      } finally {
        stubsFailing.restore();
        app.verifyUi.value = undefined;
      }

      // Interaction 2: missing unknown system -> offers 1 "Set Up" action that puts cmd in terminal WITHOUT running it.
      const sentTexts: { text: string; addNewLine: boolean | undefined; shown: boolean }[] = [];
      (
        vscode.window as unknown as { createTerminal: typeof vscode.window.createTerminal }
      ).createTerminal = (() => ({
        show: () => {
          sentTexts.push({ text: '', addNewLine: undefined, shown: true });
        },
        sendText: (text: string, addNewLine?: boolean) => {
          sentTexts.push({ text, addNewLine, shown: false });
        },
      })) as unknown as typeof vscode.window.createTerminal;

      const stubsMissing = installUiStubs();
      stubsMissing.queuePick('Acorn');
      stubsMissing.queueInfo('Set Up');
      try {
        const opened = await runAddVerificationWizard(app, { projectFilePath: fsProj } as never);
        assert.strictEqual(opened, starterPath);
        assert.deepStrictEqual(
          stubsMissing.log.infoActions,
          [['Set Up']],
          'missing tool gets exactly one Set Up action',
        );
        const cmdEntry = sentTexts.find((entry) => entry.text !== '');
        assert.strictEqual(cmdEntry?.text, 'cargo install acorn-prover');
        assert.strictEqual(
          cmdEntry?.addNewLine,
          false,
          'Set Up places the install command into the terminal WITHOUT executing it',
        );
      } finally {
        stubsMissing.restore();
      }

      // Interaction 3: missing tool with empty install_hint does not offer a dead Set Up button.
      const stubsNoHint = installUiStubs();
      try {
        await offerVerifierSetup(makeVerifier('bare', 'Bare', false, ''));
        assert.deepStrictEqual(stubsNoHint.log.infoActions, [[]]);
      } finally {
        stubsNoHint.restore();
      }

      // Interaction 4: dismissing step 1 and server-stopped error path both fail cleanly.
      const freshApp = new App();
      const stubDismiss = installUiStubs();
      stubDismiss.queuePick(undefined);
      try {
        const dismissed = await runAddVerificationWizard(freshApp);
        assert.strictEqual(dismissed, undefined, 'dismissing step 1 cancels cleanly');
      } finally {
        stubDismiss.restore();
      }

      const stubNoServer = installUiStubs();
      try {
        const result = await runAddVerificationWizard(freshApp, {
          projectFilePath: fsProj,
        } as never);
        assert.strictEqual(result, undefined, 'no running LSP reports error cleanly');
        assert.ok(
          stubNoServer.log.errorMessages.some((msg) => msg.includes('not running')),
          'user sees clear server-not-running error message',
        );
      } finally {
        stubNoServer.restore();
      }
    } finally {
      (
        vscode.window as unknown as { createTerminal: typeof vscode.window.createTerminal }
      ).createTerminal = origCreateTerminal;
      await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      removeDirRecursive(root);
    }
  });

  test('says what picking a missing system leads to, checks what installs itself and refuses what cannot', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-verify-install-'));
    const origCreateTerminal = vscode.window.createTerminal;
    try {
      const project = path.join(root, 'Ledger.Fs.fsproj');
      fs.writeFileSync(project, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');
      const proof = path.join(root, 'Ledger.zpf');
      fs.writeFileSync(proof, '// starter\n', 'utf8');
      const missing = (id: string, name: string, install: unknown, hint: string): unknown => ({
        ...makeVerifier(id, name, false, hint),
        install,
      });
      const none = 'Birch 2.0 has no build for this computer';
      const listed = [
        missing('zproof', 'ZProof', 'automatic', 'installed when it is first needed'),
        missing('birch', 'Birch', 'unsupported', none),
        missing('cedar', 'Cedar', 'manual', 'https://example.invalid/cedar'),
        missing('dogwood', 'Dogwood', 'someday', ''),
        makeVerifier('elm', 'Elm', true, ''),
      ];
      const added: unknown[] = [];
      const app = new App();
      app.client.value = {
        sendRequest: async (method: string, params: unknown): Promise<unknown> => {
          if (method === 'workspace/executeCommand') return { verifiers: listed };
          added.push(params);
          return { verifyFile: proof, openFile: proof, created: [proof] };
        },
      } as unknown as LanguageClient;
      const checked: string[] = [];
      const outcomes: (Error | undefined)[] = [undefined, new Error('the disk is full')];
      app.verifyUi.value = {
        ui: {
          verifyFile: async (file: string): Promise<void> => {
            checked.push(file);
            const outcome = outcomes.shift();
            if (outcome !== undefined) throw outcome;
          },
        },
      } as never;
      let terminals = 0;
      (vscode.window as unknown as { createTerminal: () => unknown }).createTerminal =
        (): unknown => {
          terminals += 1;
          return { show: () => undefined, sendText: () => undefined };
        };
      const choose = async (name: string): Promise<[string | undefined, PromptLog]> => {
        const stubs = installUiStubs();
        stubs.queuePick(name);
        try {
          const opened = await runAddVerificationWizard(app, { projectFilePath: project } as never);
          return [opened, stubs.log];
        } finally {
          stubs.restore();
        }
      };

      // Interaction 1: the system that installs itself is added and checked: no terminal, no page.
      const [opened, first] = await choose('ZProof');
      const items = first.quickPickItems[0] as vscode.QuickPickItem[];
      assert.deepStrictEqual(
        items.map(({ label, description }) => [label, description]),
        [
          ['Birch', '$(circle-slash) Not available'],
          ['Cedar', '$(tools) Set up'],
          ['Dogwood', '$(tools) Set up'],
          ['Elm', '$(check) Installed'],
          ['ZProof', '$(cloud-download) Installs automatically'],
        ],
      );
      assert.strictEqual(items[0]?.detail, none, 'the reason, before it is picked');
      assert.strictEqual(items[4]?.detail, 'ZProof formal guarantees');
      assert.strictEqual(opened, proof);
      assert.deepStrictEqual(checked, [proof], 'the check is what installs it');
      assert.deepStrictEqual([first.infoMessages, first.errorMessages, terminals], [[], [], 0]);

      // Interaction 2: an installation that fails is told, and the proof stays to try again.
      const [kept, second] = await choose('ZProof');
      assert.strictEqual(kept, proof);
      assert.deepStrictEqual(second.errorMessages, [
        'ZProof could not check the new proof: the disk is full',
      ]);
      assert.deepStrictEqual([checked.length, second.infoMessages, terminals], [2, [], 0]);

      // Interaction 3: a system without a build writes nothing.
      const writes = added.length;
      const [refused, third] = await choose('Birch');
      assert.strictEqual(refused, undefined);
      assert.deepStrictEqual(third.warningMessages, [`${none}.`]);
      assert.deepStrictEqual([added.length, checked.length], [writes, 2]);

      // Interaction 4: where installing is off, the user is shown the way and stays in control.
      const [, fourth] = await choose('Cedar');
      assert.deepStrictEqual(fourth.infoActions, [['Set Up']]);
      assert.deepStrictEqual([added.length, checked.length], [writes + 1, 2]);
    } finally {
      (
        vscode.window as unknown as { createTerminal: typeof vscode.window.createTerminal }
      ).createTerminal = origCreateTerminal;
      await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      removeDirRecursive(root);
    }
  });

  // [VERIFY-INSTALL]: the real editor, host, download and checker. Where the machine has
  // no checker, this check installs it; the ones that are small to download are used.
  test('the live wizard ends at Proved on a machine without the checker, in F# and C#', async function () {
    this.timeout(DOTNET_CLI_MS);
    const root = fs.mkdtempSync(path.join(requireWorkspaceRoot(), 'verify-live-'));
    const app = await liveApp();
    const client = app.client.peek();
    assert.ok(client, 'the server is running');
    const listed = await fetchVerifierCapabilities(app, client);
    try {
      for (const [id, kind] of [
        ['muro', 'fsproj'],
        ['osprey', 'csproj'],
      ] as const) {
        const system = listed.find((one) => one.id === id);
        assert.ok(system, `the host lists ${id}`);
        const project = path.join(root, id, `Ledger.${kind}`);
        fs.mkdirSync(path.dirname(project));
        fs.writeFileSync(project, '<Project Sdk="Microsoft.NET.Sdk" />\n', 'utf8');
        const stubs = installUiStubs();
        stubs.queuePick(system.display_name);
        try {
          await vscode.commands.executeCommand(CMD_VERIFY_ADD, { projectFilePath: project });
        } finally {
          stubs.restore();
        }
        const files = fs.readdirSync(path.dirname(project), { recursive: true }).map(String);
        const { errorMessages, infoMessages, warningMessages } = stubs.log;
        if (system.install === 'unsupported') {
          assert.deepStrictEqual(warningMessages, [`${system.install_hint}.`]);
          assert.deepStrictEqual(files, [path.basename(project)], 'nothing was written');
          continue;
        }
        assert.ok(system.available || system.install === 'automatic', `${id} can be used`);
        assert.deepStrictEqual([errorMessages, warningMessages, infoMessages], [[], [], []]);
        assert.ok(files.length > 1, 'the starter proof was written');
        const now = await fetchVerifierCapabilities(app, client);
        const installed = now.find((one) => one.id === id)?.available;
        assert.strictEqual(installed, true, `${id} is installed`);
        const report = app.verifyUi.peek()?.ui.store.workspaceReport.peek();
        const proved = (report?.files ?? [])
          .filter((file) => file.file_path.includes(path.join(path.basename(root), id)))
          .flatMap((file) => file.obligations);
        assert.ok(proved.length > 0, 'the new proof was checked');
        for (const one of proved) assert.strictEqual(one.verdict.kind, 'Proved', one.name);
      }
    } finally {
      await vscode.commands.executeCommand('workbench.action.closeAllEditors');
      removeDirRecursive(root);
    }
  });
});
