// Implements [FIXALL-VSCODE]: QuickPick construction, opposing-rule labelling,
// live violation counting, and reactive Code Style Rules view updates.
import * as assert from 'node:assert/strict';
import * as vscode from 'vscode';
import { App } from '../../app.js';
import { ASSOCIATED_RULES, findFixAllAssociation } from '../../fix-all-rules.generated.js';
import {
  buildCodeStyleRuleNodes,
  CodeStyleRulesProvider,
  sameViolationCounts,
} from '../../fix-all-rules-view.js';
import {
  buildFixAllQuickPickItems,
  countDiagnosticsByRule,
  parseFixAllArgument,
  parseFixAllSelection,
} from '../../fix-all-ui.js';

suite('Fix All VS Code UI ([FIXALL-VSCODE])', () => {
  test('generated rule table puts F# first and resolves F# and C# keys', () => {
    assert.ok(ASSOCIATED_RULES.length >= 6, 'generated rule table must be populated');
    assert.strictEqual(ASSOCIATED_RULES[0]?.language, 'FSharp', 'F# rules come first');

    const fsUnusedOpen = findFixAllAssociation('SLSPF0102');
    assert.ok(fsUnusedOpen !== undefined, 'SLSPF0102 must resolve');
    assert.strictEqual(fsUnusedOpen.rules[0]?.diagnosticId, 'SLSPF0102');

    const csImplicitType = findFixAllAssociation('UseImplicitType');
    assert.ok(csImplicitType !== undefined, 'UseImplicitType must resolve');
    assert.ok(
      csImplicitType.rules.some((r) => r.diagnosticId === 'IDE0008' && r.severity === 'None'),
      'UseImplicitType association turns off opposing IDE0008',
    );
  });

  test('QuickPick lists scopes, enforces primary rule by default, and marks opposing rules', () => {
    const csAssoc = findFixAllAssociation('UseImplicitType');
    const items = buildFixAllQuickPickItems(['document', 'project', 'solution'], csAssoc);
    const scopes = items.filter((item) => item.itemKind === 'scope');
    assert.deepStrictEqual(
      scopes.map((s) => s.scopeValue),
      ['document', 'project', 'solution'],
    );
    assert.strictEqual(scopes[0]?.picked, true);

    const opposing = items.find((item) => item.diagnosticId === 'IDE0008');
    assert.ok(opposing !== undefined, 'opposing IDE0008 is shown');
    assert.strictEqual(opposing.opposing, true);
    assert.strictEqual(opposing.description, 'will be turned off');
    assert.strictEqual(opposing.picked, false);

    const parsedEnforce = parseFixAllSelection(
      items.filter((i) => i.scopeValue === 'solution' || i.diagnosticId === 'IDE0007'),
      ['document', 'project', 'solution'],
    );
    assert.deepStrictEqual(parsedEnforce, { scope: 'solution', enforce: true });

    const parsedFixOnly = parseFixAllSelection(
      items.filter((i) => i.scopeValue === 'project'),
      ['document', 'project', 'solution'],
    );
    assert.deepStrictEqual(parsedFixOnly, { scope: 'project', enforce: false });

    const parsedBroadest = parseFixAllSelection(
      items.filter((i) => i.scopeValue === 'document' || i.scopeValue === 'solution'),
      ['document', 'project', 'solution'],
    );
    assert.deepStrictEqual(
      parsedBroadest,
      { scope: 'solution', enforce: false },
      'leaving Document ticked while ticking Solution must select the broader Solution scope',
    );

    const unordered = buildFixAllQuickPickItems(['solution', 'document', 'project'], csAssoc);
    const parsedUnordered = parseFixAllSelection(
      unordered.filter((i) => i.scopeValue === 'solution' || i.scopeValue === 'document'),
      ['solution', 'document', 'project'],
    );
    assert.deepStrictEqual(
      parsedUnordered,
      { scope: 'solution', enforce: false },
      'scope rank must pick solution over document regardless of host array order',
    );
  });

  test('diagnostic counts and Code Style Rules provider update reactively via App Signals', () => {
    const app = new App();
    const provider = new CodeStyleRulesProvider(app);
    let refreshes = 0;
    const sub = provider.onDidChangeTreeData(() => {
      refreshes += 1;
    });
    try {
      const uri = vscode.Uri.file('/workspace/Program.fs');
      const d1 = new vscode.Diagnostic(
        new vscode.Range(0, 0, 0, 10),
        'Unused open',
        vscode.DiagnosticSeverity.Warning,
      );
      d1.code = 'SLSPF0102';
      const d2 = new vscode.Diagnostic(
        new vscode.Range(1, 0, 1, 10),
        'Unused open',
        vscode.DiagnosticSeverity.Warning,
      );
      d2.code = { value: 'slspf0102', target: uri };

      const counts = countDiagnosticsByRule([[uri, [d1, d2]]]);
      app.fixAllViolations.value = counts;
      assert.strictEqual(refreshes, 1, 'updating App.fixAllViolations must fire tree refresh');
      assert.strictEqual(sameViolationCounts(counts, new Map([['SLSPF0102', 2]])), true);
      assert.strictEqual(sameViolationCounts(counts, new Map([['SLSPF0102', 1]])), false);

      const rows = buildCodeStyleRuleNodes(app.fixAllViolations.peek());
      const openRow = rows.find((row) => row.rule.diagnosticId === 'SLSPF0102');
      assert.ok(openRow !== undefined);
      assert.strictEqual(openRow.violations, 2);

      const treeItem = provider.getTreeItem(openRow);
      assert.ok(String(treeItem.description).includes('2 violations'));
      assert.strictEqual(treeItem.contextValue, 'codeStyleRule');

      const parsed = parseFixAllArgument({
        uri: uri.toString(),
        fixKey: 'SLSPF0102',
        title: 'Remove unused open',
        scopes: ['document', 'project', 'solution'],
        scope: 'solution',
        enforce: true,
      });
      assert.strictEqual(parsed?.scope, 'solution');
      assert.strictEqual(parsed?.enforce, true);
    } finally {
      sub.dispose();
      provider.dispose();
    }
  });
});
