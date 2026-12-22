// Go to Proof Definition: a Muro-generated xUnit fact in the Test Explorer
// opens the `.muro` equation it checks, through the host's syntax tree of the
// test's DisplayName. F# first, then C#, then a hand-written test that has no
// equation and must open nothing.
//
// Covers [VERIFY-UI-TEST-EXPLORER], [VERIFY-INVARIANTS-SOUNDNESS].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { CMD_GO_TO_PROOF } from '../../test-proof-origin.js';
import { assertReachableCommand } from './extension-manifest-kit';
import { useLspTestSuite } from './lsp-suite-kit';
import { authoredPackageJson } from './run-debug-kit';
import { comparablePath, mustHave } from './test-helpers';
import { LSP_RESPONSE_MS } from './test-timeouts';

/** Eight lines of preamble put `round-ok` on line 9, as the labels say. */
const BOOK = '-- rounding.muro\n\n\n\n\n\n\n\ndef round-ok : evidence {1 ≡ 1 : Nat} := refl\n';

/** What `muro emit rounding.muro --backend fsharp-test` writes, plus one hand-written fact. */
const FSHARP_TESTS =
  'module roundingTests\nopen Xunit\n\n' +
  '// rounding.muro:9 round-ok\n[<Fact(DisplayName = "rounding.muro:9 round-ok")>]\n' +
  'let round_ok () =\n    Assert.Equal(1, 1)\n\n' +
  '[<Fact>]\nlet hand_written () =\n    Assert.True(true)\n';

/** What `muro emit proofs/rounding.muro --backend csharp-test` writes. */
const CSHARP_TESTS =
  'public class roundingTests\n{\n' +
  '    [Xunit.Fact(DisplayName = "proofs/rounding.muro:9 round-ok")]\n' +
  '    public void round_ok()\n    {\n    }\n}\n';

function write(file: string, text: string): vscode.Uri {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text, 'utf8');
  return vscode.Uri.file(file);
}

/** A Test Explorer row declared at zero-based `line` of `uri`, as discovery builds one. */
function row(
  controller: vscode.TestController,
  id: string,
  uri: vscode.Uri,
  line: number,
): vscode.TestItem {
  const item = controller.createTestItem(id, id.split('.').at(-1) ?? id, uri);
  item.range = new vscode.Range(line, 4, line, 12);
  return item;
}

async function goToProof(item: vscode.TestItem): Promise<vscode.TextEditor | undefined> {
  return vscode.commands.executeCommand<vscode.TextEditor | undefined>(CMD_GO_TO_PROOF, item);
}

suite('Test Explorer — Go to Proof Definition', () => {
  const tmpDir = useLspTestSuite('proof-origin-');

  test('a generated F# or C# fact opens its Muro equation; a hand-written test opens nothing', async function () {
    this.timeout(LSP_RESPONSE_MS * 4);
    const ledger = path.join(tmpDir(), 'Ledger');
    const book = path.join(ledger, 'rounding.muro');
    write(book, BOOK);
    const fsTests = write(path.join(ledger, 'Tests', 'roundingTests.fs'), FSHARP_TESTS);
    const controller = vscode.tests.createTestController(
      'proof-origin-probe',
      'Proof origin probe',
    );
    try {
      // Interaction 1 — F#: the fact two folders below the book opens the equation line.
      const fsEditor = mustHave(
        await goToProof(row(controller, 'roundingTests.round_ok', fsTests, 5)),
        'the F# fact opens its equation',
      );
      assert.equal(comparablePath(fsEditor.document.uri.fsPath), comparablePath(book));
      assert.equal(fsEditor.document.languageId, 'muro', 'the book opens as Muro');
      assert.equal(fsEditor.selection.start.line, 8, 'rounding.muro:9 is the ninth line');
      assert.ok(fsEditor.document.lineAt(8).text.startsWith('def round-ok'));

      // Interaction 2 — C#: a label naming a subfolder resolves from the project root.
      const proofsBook = path.join(ledger, 'proofs', 'rounding.muro');
      write(proofsBook, BOOK);
      const csTests = write(path.join(ledger, 'Ledger.Tests', 'roundingTests.cs'), CSHARP_TESTS);
      const csEditor = mustHave(
        await goToProof(row(controller, 'roundingTests.round_ok', csTests, 3)),
        'the C# fact opens its equation',
      );
      assert.equal(comparablePath(csEditor.document.uri.fsPath), comparablePath(proofsBook));
      assert.equal(csEditor.selection.start.line, 8);
      assert.equal(
        comparablePath(
          mustHave(vscode.window.activeTextEditor, 'the active editor').document.uri.fsPath,
        ),
        comparablePath(proofsBook),
      );

      // Interaction 3 — a hand-written fact and a row without a source open nothing.
      const before = vscode.window.activeTextEditor?.document.uri.toString();
      assert.equal(
        await goToProof(row(controller, 'roundingTests.hand_written', fsTests, 9)),
        undefined,
      );
      assert.equal(
        await goToProof(controller.createTestItem('no-source', 'no-source')),
        undefined,
        'a row with no uri has nothing to trace',
      );
      assert.equal(
        vscode.window.activeTextEditor?.document.uri.toString(),
        before,
        'no editor moved',
      );
    } finally {
      controller.dispose();
    }

    // The command is offered on Test Explorer rows and hidden from the palette, which has no row to pass.
    const menus = authoredPackageJson().contributes?.menus as Record<
      string,
      { command: string; when?: string }[]
    >;
    assert.ok(
      (menus['testing/item/context'] ?? []).some((menu) => menu.command === CMD_GO_TO_PROOF),
      'Go to Proof Definition is on the Test Explorer item menu',
    );
    assert.ok(
      (menus['commandPalette'] ?? []).some(
        (menu) => menu.command === CMD_GO_TO_PROOF && menu.when === 'false',
      ),
      'the palette has no Test Explorer row to pass, so it hides the command',
    );
    assertReachableCommand(CMD_GO_TO_PROOF, await vscode.commands.getCommands(true));
  });
});
