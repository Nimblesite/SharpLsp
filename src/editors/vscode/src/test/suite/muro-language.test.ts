// A Muro book is a first-class file: it opens as Muro, its proof syntax is
// coloured by the shipped grammar, `--` toggles comments, and every
// `sharplsp.verify.*` setting reaches the host's `[verify]` layer while the
// tool paths stay out of an untrusted workspace's reach.
//
// Covers [VERIFY-UI-MURO-LANG], [VERIFY-CONFIG], [VERIFY-INVARIANTS-SAFETY], [VERIFY-TESTING].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { verifySettings } from '../../config.js';
import { buildInitializationOptions, trustGrantSettings } from '../../solution-load.js';
import {
  assertContributedSetting,
  assertLanguageConfigured,
  assertLanguageOwnsExtension,
  assertTrustRestricted,
  languageNamed,
  readLanguageConfiguration,
} from './extension-manifest-kit';
import {
  closeAllEditors,
  mustHave,
  openExistingFile,
  removeDirRecursive,
  requireWorkspaceRoot,
} from './test-helpers';

/** One token `_workbench.captureSyntaxTokens` reports: its text and its scope stack. */
interface SyntaxToken {
  readonly c: string;
  readonly t: string;
}

/** The scopes the grammar gives the first token whose text is `text`. */
function scopesOf(tokens: readonly SyntaxToken[], text: string): string {
  return mustHave(
    tokens.find((token) => token.c.trim() === text),
    `a "${text}" token`,
  ).t;
}

async function tokensOf(uri: vscode.Uri): Promise<SyntaxToken[]> {
  const tokens: unknown = await vscode.commands.executeCommand(
    '_workbench.captureSyntaxTokens',
    uri,
  );
  assert.ok(Array.isArray(tokens) && tokens.length > 0, 'the grammar tokenizes the book');
  return tokens as SyntaxToken[];
}

async function setVerify(key: string, value: unknown): Promise<void> {
  await vscode.workspace
    .getConfiguration('sharplsp.verify')
    .update(key, value, vscode.ConfigurationTarget.Global);
}

suite('Muro language — a proof book opens, colours and comments as Muro', () => {
  teardown(closeAllEditors);

  test('Ledger.muro opens as Muro and the grammar colours declarations, binders and holes', async function () {
    this.timeout(30_000);
    // Interaction 1 — the user opens a committed Muro book.
    assertLanguageOwnsExtension('muro', '.muro');
    const { doc, uri } = await openExistingFile(requireWorkspaceRoot(), 'Ledger.muro');
    assert.equal(doc.languageId, 'muro', 'a .muro file opens as Muro, never plain text');
    assertLanguageConfigured('muro');

    // Interaction 2 — the grammar colours what the book declares and proves.
    const tokens = await tokensOf(uri);
    assert.match(
      scopesOf(tokens, "-- Ledger.muro: the upper-bound model behind Ledger.Core's clamp."),
      /comment\.line\.double-dash\.muro/,
    );
    assert.match(scopesOf(tokens, 'data'), /keyword\.declaration\.muro/);
    assert.match(
      scopesOf(tokens, 'Bound'),
      /entity\.name\.type\.muro/,
      'a data type is a type name',
    );
    assert.match(
      scopesOf(tokens, 'clamp-upper'),
      /entity\.name\.function\.muro/,
      'a hyphenated name is one name',
    );
    assert.match(
      scopesOf(tokens, 'in-range'),
      /entity\.name\.function\.muro/,
      '`in` inside a name is no keyword',
    );
    assert.match(
      scopesOf(tokens, 'end-of-day'),
      /entity\.name\.function\.muro/,
      '`end` inside a name is no keyword',
    );
    assert.match(scopesOf(tokens, 'run'), /storage\.modifier\.tag\.muro/);
    assert.match(scopesOf(tokens, 'evidence'), /storage\.modifier\.tag\.muro/);
    assert.match(scopesOf(tokens, 'Π'), /keyword\.operator\.binder\.muro/);
    assert.match(scopesOf(tokens, 'λ'), /keyword\.operator\.binder\.muro/);
    assert.match(scopesOf(tokens, '%1'), /storage\.modifier\.quantity\.muro/);
    assert.match(scopesOf(tokens, '≡'), /keyword\.operator\.muro/);
    assert.match(scopesOf(tokens, 'Nat'), /support\.type\.muro/);
    // `->` ends a word (Muro grammar), so `Nat->Nat` is a type, an arrow and a type.
    const arrow = tokens.findIndex((token) => token.c.trim() === '->');
    assert.equal(tokens[arrow - 1]?.c.trim(), 'Nat', 'the word before `->` stops at the arrow');
    assert.match(tokens[arrow - 1]?.t ?? '', /support\.type\.muro/, '`Nat` before `->` is a type');
    assert.match(tokens[arrow]?.t ?? '', /keyword\.operator\.muro/, '`->` is the arrow');
    // `-o` is the linear arrow, but inside a name such as `keep-only` it is part of the name.
    assert.ok(
      tokens.every((token) => token.c.trim() !== '-o'),
      '`keep-only` is one name, never `keep` + `-o` + `nly`',
    );
    assert.ok(
      tokens.some((token) => token.c.includes('keep-only') && !token.t.includes('keyword')),
    );
    assert.match(scopesOf(tokens, 'refl'), /constant\.language\.muro/);
    assert.match(
      scopesOf(tokens, '?'),
      /keyword\.other\.hole\.muro/,
      'an unsolved hole stands out',
    );
    assert.match(scopesOf(tokens, '\\n'), /constant\.character\.escape\.muro/);
    assert.match(scopesOf(tokens, 'Clamp at the upper bound.'), /string\.quoted\.double\.muro/);

    // Interaction 3 — the shipped configuration matches Muro's lexical rules.
    const configuration = readLanguageConfiguration(languageNamed('muro').configuration ?? '');
    assert.deepEqual(
      configuration.comments,
      { lineComment: '--' },
      'Muro has `--` line comments only',
    );
    const word = mustHave(
      doc.getWordRangeAtPosition(new vscode.Position(5, 7)),
      'a word at clamp-upper',
    );
    assert.equal(doc.getText(word), 'clamp-upper', 'double-click selects a whole hyphenated name');
    assert.equal(doc.lineAt(5).text.slice(0, 3), 'def', 'the fixture line is the declaration');
    const step = doc.lineAt(14).text;
    const nat = mustHave(
      doc.getWordRangeAtPosition(new vscode.Position(14, step.indexOf('Nat->') + 1)),
      'a word at the Nat before ->',
    );
    assert.equal(doc.getText(nat), 'Nat', 'double-click on `Nat->Nat` selects `Nat`, not `Nat-`');
  });

  test('Toggle Line Comment writes and removes Muro `--` comments', async function () {
    this.timeout(30_000);
    const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'slsp-muro-'));
    try {
      const file = path.join(scratch, 'Toggle.muro');
      fs.writeFileSync(file, 'def one : run Nat := 1\ndef two : run Nat := 2\n', 'utf8');
      const { doc } = await openExistingFile(scratch, 'Toggle.muro');
      const editor = mustHave(vscode.window.activeTextEditor, 'the Muro editor');
      assert.equal(doc.languageId, 'muro');

      // Interaction 1 — comment and uncomment the first line.
      editor.selection = new vscode.Selection(0, 0, 0, 0);
      await vscode.commands.executeCommand('editor.action.commentLine');
      assert.equal(doc.lineAt(0).text, '-- def one : run Nat := 1', 'the line gains `-- `');
      assert.equal(doc.lineAt(1).text, 'def two : run Nat := 2', 'only the selected line changes');
      assert.ok(doc.isDirty, 'the toggle is a real edit');
      await vscode.commands.executeCommand('editor.action.commentLine');
      assert.equal(doc.lineAt(0).text, 'def one : run Nat := 1', 'a second toggle uncomments');

      // Interaction 2 — toggle both lines together: comments both, then uncomments both.
      editor.selection = new vscode.Selection(0, 0, 1, doc.lineAt(1).text.length);
      await vscode.commands.executeCommand('editor.action.commentLine');
      assert.equal(doc.lineAt(0).text, '-- def one : run Nat := 1');
      assert.equal(doc.lineAt(1).text, '-- def two : run Nat := 2');
      await vscode.commands.executeCommand('editor.action.commentLine');
      assert.equal(doc.lineAt(0).text, 'def one : run Nat := 1', 'uncomments first line');
      assert.equal(doc.lineAt(1).text, 'def two : run Nat := 2', 'uncomments second line');

      // Interaction 3 — a selection that is only partly commented comments every line, and
      // toggling it again takes back exactly that, keeping the author's own comment.
      editor.selection = new vscode.Selection(0, 0, 0, 0);
      await vscode.commands.executeCommand('editor.action.commentLine');
      editor.selection = new vscode.Selection(0, 0, 1, doc.lineAt(1).text.length);
      await vscode.commands.executeCommand('editor.action.commentLine');
      assert.equal(doc.lineAt(0).text, '-- -- def one : run Nat := 1', 'mixed: the first line');
      assert.equal(doc.lineAt(1).text, '-- def two : run Nat := 2', 'mixed: the second line');
      await vscode.commands.executeCommand('editor.action.commentLine');
      assert.equal(doc.lineAt(0).text, '-- def one : run Nat := 1', 'its own comment stays');
      assert.equal(doc.lineAt(1).text, 'def two : run Nat := 2', 'code is code again');
    } finally {
      await vscode.commands.executeCommand('workbench.action.revertAndCloseActiveEditor');
      await closeAllEditors();
      removeDirRecursive(scratch);
    }
  });

  test('sharplsp.verify.* settings default like sharplsp.toml, restrict tool paths and reach the host', async function () {
    this.timeout(30_000);
    // Interaction 1 — a fresh install: every shared setting equals the host's `[verify]` default,
    // `paths` is a generic trust-restricted map, and no single-verifier option is contributed.
    assertContributedSetting('sharplsp.verify.verifiers', []);
    assertContributedSetting('sharplsp.verify.verifyOnSave', true);
    assertContributedSetting('sharplsp.verify.timeoutSecs', 30);
    assertContributedSetting('sharplsp.verify.installTools', true);
    assertContributedSetting('sharplsp.verify.paths', {});
    assertTrustRestricted('sharplsp.verify.paths');
    assert.deepEqual(verifySettings(), {}, 'nothing set: sharplsp.toml stays in charge');
    assert.deepEqual(buildInitializationOptions([], undefined, verifySettings()), {
      solutionPicker: true,
    });
    assert.deepEqual(buildInitializationOptions([], undefined, verifySettings(), false), {
      solutionPicker: true,
      workspaceTrusted: false,
    });
    assert.deepEqual(buildInitializationOptions([], undefined, verifySettings(), true), {
      solutionPicker: true,
      workspaceTrusted: true,
    });
    // A trust grant resends the whole startup layer: the host replaces its client layer.
    const startup = buildInitializationOptions(
      ['.cshtml'],
      undefined,
      { verifiers: ['muro'] },
      false,
    );
    assert.deepEqual(trustGrantSettings(startup), {
      workspaceTrusted: true,
      sharplsp: { templates: { extensions: ['.cshtml'] }, verify: { verifiers: ['muro'] } },
    });
    assert.deepEqual(trustGrantSettings(buildInitializationOptions([], undefined)), {
      workspaceTrusted: true,
      sharplsp: {},
    });

    // Interaction 2 — the user enables verifiers and configures arbitrary tool paths generically.
    try {
      await setVerify('verifiers', ['lean', 'muro']);
      await setVerify('verifyOnSave', false);
      await setVerify('installTools', false);
      await setVerify('paths', {
        customVerifier: '/opt/custom/bin/verifier',
        otherTool: '/opt/other/bin/tool',
        blankIgnored: '   ',
      });
      const layer = verifySettings();
      assert.deepEqual(layer, {
        verifiers: ['lean', 'muro'],
        verify_on_save: false,
        install_tools: false,
        paths: {
          customVerifier: '/opt/custom/bin/verifier',
          otherTool: '/opt/other/bin/tool',
        },
      });
      assert.deepEqual(buildInitializationOptions(['razorx'], undefined, layer), {
        solutionPicker: true,
        sharplsp: { templates: { extensions: ['razorx'] }, verify: layer },
      });
      assert.equal(
        Object.hasOwn(layer, 'timeout_secs'),
        false,
        'an unset setting never shadows the workspace sharplsp.toml',
      );
    } finally {
      // Interaction 3 — clearing them leaves no residue.
      for (const key of ['verifiers', 'verifyOnSave', 'installTools', 'paths']) {
        await setVerify(key, undefined);
      }
    }
    assert.deepEqual(verifySettings(), {}, 'cleared settings drop out of the layer');
  });
});
