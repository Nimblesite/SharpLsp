// [NETFX-CONTEXT] [VSCODE-REACTIVITY-STATE]: the framework status follows focus
// immediately, even while the new document's language server read is pending.
import * as assert from 'node:assert/strict';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { createSolution } from './dotnet-project-kit';
import { assertStatusShows, frameworkStatusOf, SELECT_TARGET_FRAMEWORK } from './netfx-context-kit';
import { loadSolutionInServer } from './real-repo-helpers';
import { writeCSharpConsole, writeFSharpConsole } from './run-debug-fixtures';
import { useScratchParent } from './test-explorer-harness';
import { closeAllEditors } from './test-helpers';
import { FIXTURE_BUILD_MS } from './test-timeouts';

const FRAMEWORKS = ['net10.0', 'net8.0'];

async function focus(sourceFile: string): Promise<void> {
  await vscode.window.showTextDocument(vscode.Uri.file(sourceFile), { preview: false });
}

suite('Target framework status [NETFX-CONTEXT]', () => {
  const scratch = useScratchParent('sharplsp-framework-focus-');

  test('focus clears the previous framework immediately and restores the new document context', async function () {
    this.timeout(FIXTURE_BUILD_MS);
    const { api, root } = scratch();
    const options = { properties: { TargetFrameworks: FRAMEWORKS.join(';') } };
    const fsharp = writeFSharpConsole(path.join(root, 'FSharp'), 'FSharp', options);
    const csharp = writeCSharpConsole(path.join(root, 'CSharp'), 'CSharp');
    const solution = await createSolution(root, 'FrameworkFocus', [
      fsharp.projectFile,
      csharp.projectFile,
    ]);
    await loadSolutionInServer(solution);

    try {
      await focus(fsharp.sourceFile);
      await assertStatusShows(api, 'net10.0', FRAMEWORKS);
      await vscode.commands.executeCommand(SELECT_TARGET_FRAMEWORK, 'net8.0');
      await assertStatusShows(api, 'net8.0', FRAMEWORKS);

      const status = frameworkStatusOf(api);
      const snapshots: (boolean | string | readonly string[] | undefined)[][] = [];
      const subscription = vscode.window.onDidChangeActiveTextEditor((editor) => {
        if (editor?.document.languageId === 'csharp') {
          snapshots.push([status.visible, status.active, status.available]);
        }
      });
      try {
        await focus(csharp.sourceFile);
        assert.deepStrictEqual(
          snapshots,
          [[false, undefined, []]],
          'no F# context in the C# editor',
        );
      } finally {
        subscription.dispose();
      }

      await focus(fsharp.sourceFile);
      await assertStatusShows(api, 'net8.0', FRAMEWORKS);
    } finally {
      await closeAllEditors();
    }
  });
});
