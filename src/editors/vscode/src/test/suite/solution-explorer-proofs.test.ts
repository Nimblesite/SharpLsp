// A project's proof files sit in a Proofs folder beside its Dependencies: Muro
// books and Lean proofs anywhere under the project, never build output, each
// owned by the deepest project holding it, and the folder follows files as they
// come and go without a refresh.
//
// Covers [VERIFY-UI-SOLUTION-EXPLORER], [VERIFY-INVARIANTS-FOOTPRINT], [SE-ACTIVE-EDITOR-SYNC].
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { buildProofFileGlob } from '../../proof-files.js';
import { activeExplorerProvider, type ExplorerProvider } from './explorer-kit';
import { useLspTestSuite } from './lsp-suite-kit';
import { mustHave, pollUntilResult, requireWorkspaceRoot, writeFileWithDirs } from './test-helpers';
import { LSP_RESPONSE_MS } from './test-timeouts';
import { nodeLabel } from './tree-node-kit';

/** The fields of a Solution Explorer row this suite reads. */
interface ProofRow {
  readonly label?: string | { label: string };
  readonly children?: ProofRow[];
  readonly contextValue?: string;
  readonly description?: string | boolean;
  readonly resourceUri?: vscode.Uri;
  readonly command?: vscode.Command;
  readonly iconPath?: vscode.TreeItem['iconPath'];
}

const FSHARP_PROJECT = '{F2A71F9B-5D33-465A-A702-920D77279786}';
const POLL_MS = 20_000;

/** Write an F# project with one module; F# compiles only what it names, so the fixture csproj never globs it. */
function writeFsproj(dir: string, name: string): void {
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(
    path.join(dir, `${name}.fsproj`),
    '<Project Sdk="Microsoft.NET.Sdk">\n' +
      '  <PropertyGroup><TargetFramework>net9.0</TargetFramework></PropertyGroup>\n' +
      '  <ItemGroup><Compile Include="Library.fs" /></ItemGroup>\n</Project>\n',
  );
  fs.writeFileSync(
    path.join(dir, 'Library.fs'),
    `module ${name.replace('.', '')}\n\nlet one = 1\n`,
  );
}

/** Ledger/Ledger.fsproj and Ledger/Tests/Ledger.Tests.fsproj in one solution. */
function writeLedgerSolution(root: string): { slnPath: string; ledger: string; tests: string } {
  const ledger = path.join(root, 'Ledger');
  const tests = path.join(ledger, 'Tests');
  writeFsproj(ledger, 'Ledger');
  writeFsproj(tests, 'Ledger.Tests');
  const entry = (name: string, file: string, id: number): string =>
    `Project("${FSHARP_PROJECT}") = "${name}", "${file}", "{00000000-0000-0000-0000-00000000000${String(id)}}"\nEndProject`;
  const slnPath = path.join(root, 'Ledger.sln');
  fs.writeFileSync(
    slnPath,
    [
      'Microsoft Visual Studio Solution File, Format Version 12.00',
      entry('Ledger', 'Ledger/Ledger.fsproj', 1),
      entry('Ledger.Tests', 'Ledger/Tests/Ledger.Tests.fsproj', 2),
      'Global',
      'EndGlobal',
    ].join('\n'),
  );
  return { slnPath, ledger, tests };
}

/** The Proofs folder of the project labelled `name (name.fsproj)`, or undefined when it has none. */
function proofFolder(provider: ExplorerProvider<ProofRow>, name: string): ProofRow | undefined {
  const projects = provider.getChildren()?.flatMap((root) => root.children ?? []) ?? [];
  const project = projects.find((row) => nodeLabel(row) === `${name} (${name}.fsproj)`);
  return project?.children?.find((row) => nodeLabel(row) === 'Proofs');
}

/** The Proofs rows of the project labelled `name (name.fsproj)`, or undefined when it has none. */
function proofRows(provider: ExplorerProvider<ProofRow>, name: string): ProofRow[] | undefined {
  return proofFolder(provider, name)?.children;
}

/** Poll until `name`'s Proofs rows are labelled exactly `expected`, in order. */
async function expectProofs(
  provider: ExplorerProvider<ProofRow>,
  name: string,
  expected: readonly string[],
): Promise<ProofRow[]> {
  const rows = await pollUntilResult(
    async () => proofRows(provider, name) ?? [],
    (current) => current.map(nodeLabel).join('|') === expected.join('|'),
    POLL_MS,
  );
  assert.deepEqual(rows.map(nodeLabel), expected, `${name} Proofs rows`);
  return rows;
}

/**
 * Wait until the editor has applied the exclusion: a file made beside `folder` is announced
 * and the one made in it just before is not. Leaves `announced` empty.
 */
async function untilUnwatched(folder: string, announced: string[]): Promise<void> {
  let round = 0;
  await pollUntilResult(
    async () => {
      round += 1;
      const inside = path.join(folder, `probe-${String(round)}.txt`);
      const outside = `${folder.replace('unwatched-', 'watched-')}-${String(round)}.txt`;
      fs.writeFileSync(inside, '');
      fs.writeFileSync(outside, '');
      try {
        await pollUntilResult(async () => announced.includes(outside), Boolean, POLL_MS);
      } finally {
        fs.rmSync(outside, { force: true });
        fs.rmSync(inside);
      }
      return announced.includes(inside);
    },
    (heard) => !heard,
    2 * POLL_MS,
  );
  announced.length = 0;
}

suite('Solution Explorer — Proofs folder', () => {
  useLspTestSuite('proofs-');

  test('buildProofFileGlob derives patterns solely from host VerifierInfo', () => {
    assert.equal(buildProofFileGlob([]), undefined, 'empty capabilities watch nothing');
    assert.equal(
      buildProofFileGlob([
        { extensions: ['.cs', '.fs', '.csproj', '.fsproj'], manifest_files: [] },
      ]),
      undefined,
      '.NET source/project extensions are never duplicated into the Proofs folder',
    );
    assert.equal(
      buildProofFileGlob([{ extensions: ['proof'], manifest_files: [] }]),
      '**/*.proof',
      'a single extension produces a clean single-pattern glob',
    );
    assert.equal(
      buildProofFileGlob([
        { extensions: ['.muro', '.cs'], manifest_files: ['verified.json'] },
        {
          extensions: ['.LEAN', '.muro', '../bad'],
          manifest_files: ['laws-manifest.json', 'sub/ignored.json', '  '],
        },
      ]),
      '**/{*.lean,*.muro,laws-manifest.json,verified.json}',
      'multiple verifiers merge, deduplicate, sort, skip .NET sources and reject paths',
    );
  });

  test('proof files appear under their own project, follow the disk and open from the tree', async function () {
    this.timeout(LSP_RESPONSE_MS + 4 * POLL_MS);
    const provider = activeExplorerProvider<ProofRow>();
    // Scratch INSIDE the workspace: proof discovery searches workspace folders only.
    const scratch = fs.mkdtempSync(path.join(requireWorkspaceRoot(), 'proofs-se-'));
    try {
      const { slnPath, ledger, tests } = writeLedgerSolution(scratch);
      writeFileWithDirs(path.join(ledger, 'Clamp.muro'), 'def one : run Nat := 1\n');
      writeFileWithDirs(path.join(ledger, 'proofs', 'Clamp.lean'), 'theorem one : 1 = 1 := rfl\n');
      writeFileWithDirs(path.join(ledger, 'bin', 'Debug', 'Gen.muro'), 'def gen : run Nat := 0\n');
      writeFileWithDirs(path.join(ledger, 'obj', 'Gen.lean'), 'theorem gen : 0 = 0 := rfl\n');
      writeFileWithDirs(path.join(tests, 'Owned.muro'), 'def owned : run Nat := 2\n');

      // Interaction 1 — load the solution: each project lists only the proofs it owns.
      await provider.loadSolution(slnPath);
      const ledgerRows = await expectProofs(provider, 'Ledger', ['Clamp.muro', 'Clamp.lean']);
      await expectProofs(provider, 'Ledger.Tests', ['Owned.muro']);
      const lean = mustHave(ledgerRows[1], 'the Clamp.lean row');
      assert.equal(lean.description, 'proofs', 'a nested proof names its subfolder');
      assert.equal(lean.contextValue, 'proofFile');
      assert.equal(lean.resourceUri?.fsPath, path.join(ledger, 'proofs', 'Clamp.lean'));
      assert.equal(ledgerRows[0]?.description, undefined, 'a proof beside the project has none');
      const folderIcon = proofFolder(provider, 'Ledger')?.iconPath;
      assert.ok(folderIcon instanceof vscode.ThemeIcon, 'the Proofs folder has a theme icon');
      assert.equal(folderIcon.id, 'shield', 'a neutral icon: listing proofs is no verdict');
      assert.equal(folderIcon.color, undefined, 'no verdict colour before anything is checked');

      // Interaction 2 — the disk changes: the folder follows without a refresh.
      writeFileWithDirs(path.join(ledger, 'Rounding.muro'), 'def two : run Nat := 2\n');
      await expectProofs(provider, 'Ledger', ['Clamp.muro', 'Rounding.muro', 'Clamp.lean']);
      fs.rmSync(path.join(ledger, 'Clamp.muro'));
      await expectProofs(provider, 'Ledger', ['Rounding.muro', 'Clamp.lean']);
      fs.rmSync(path.join(tests, 'Owned.muro'));
      const gone = await pollUntilResult(
        async () => proofRows(provider, 'Ledger.Tests'),
        (rows) => rows === undefined,
        POLL_MS,
      );
      assert.equal(gone, undefined, 'a project with no proofs shows no Proofs folder');
      // A burst (a checkout, `lake update`) settles on the final disk state, not a stale scan.
      const burst = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'].map((stem) => `${stem}.muro`);
      for (const book of burst) writeFileWithDirs(path.join(tests, book), 'def b : run Nat := 0\n');
      for (const book of burst.slice(0, 5)) fs.rmSync(path.join(tests, book));
      const settled = await expectProofs(provider, 'Ledger.Tests', burst.slice(5));
      assert.ok(
        settled.every((row) => row.contextValue === 'proofFile'),
        'every settled row is a proof file',
      );
      for (const book of burst.slice(5)) fs.rmSync(path.join(tests, book));

      // A folder that arrives whole, as a checkout brings it, is announced as one folder.
      const staged = path.join(ledger, 'bin', 'Arrived');
      writeFileWithDirs(path.join(staged, 'deep', 'Moved.muro'), 'def moved : run Nat := 4\n');
      const arrived = path.join(tests, 'Arrived');
      fs.renameSync(staged, arrived);
      await expectProofs(provider, 'Ledger.Tests', ['Moved.muro']);
      fs.rmSync(path.join(arrived, 'deep', 'Moved.muro'));

      // Interaction 3 — click a proof row: it opens that file.
      const rows = await expectProofs(provider, 'Ledger', ['Rounding.muro', 'Clamp.lean']);
      const command = mustHave(rows[0]?.command, 'the Rounding.muro row command');
      await vscode.commands.executeCommand(command.command, ...(command.arguments ?? []));
      const opened = mustHave(vscode.window.activeTextEditor, 'the opened proof').document;
      assert.equal(opened.uri.fsPath, path.join(ledger, 'Rounding.muro'));
      assert.equal(opened.languageId, 'muro', 'the proof opens as Muro');

      // Interaction 4 — workspace/solution-root proofs (owned by no project) appear under the solution.
      writeFileWithDirs(path.join(scratch, 'proofs', 'Shared.muro'), 'def shared : run Nat := 3\n');
      const solutionRows = await pollUntilResult(
        async () =>
          provider
            .getChildren()
            ?.flatMap((root) => root.children ?? [])
            .find((row) => nodeLabel(row) === 'Proofs')?.children ?? [],
        (current) => current.map(nodeLabel).join('|') === 'Shared.muro',
        POLL_MS,
      );
      assert.deepEqual(solutionRows.map(nodeLabel), ['Shared.muro']);
      assert.equal(solutionRows[0]?.description, 'proofs');
    } finally {
      provider.clear();
      fs.rmSync(scratch, { recursive: true, force: true });
    }
  });

  test('proofs come and go in folders the editor never watches', async function () {
    this.timeout(LSP_RESPONSE_MS + 8 * POLL_MS);
    const provider = activeExplorerProvider<ProofRow>();
    const files = vscode.workspace.getConfiguration('files');
    const before = files.inspect('watcherExclude')?.workspaceValue;
    // No event at all, on every OS: what Linux does to a folder made inside a brand-new one.
    await files.update(
      'watcherExclude',
      { '**/unwatched-*/**': true, '**/unwatched-*': true },
      vscode.ConfigurationTarget.Workspace,
    );
    const scratch = fs.mkdtempSync(path.join(requireWorkspaceRoot(), 'unwatched-'));
    const announced: string[] = [];
    const watcher = vscode.workspace.createFileSystemWatcher('**/*');
    const note = ({ fsPath }: vscode.Uri): number => announced.push(fsPath);
    const listeners = [watcher.onDidCreate(note), watcher.onDidDelete(note)];
    try {
      await untilUnwatched(scratch, announced);
      const { slnPath, ledger, tests } = writeLedgerSolution(scratch);
      const nested = path.join(ledger, 'proofs', 'Clamp.lean');
      writeFileWithDirs(nested, 'theorem one : 1 = 1 := rfl\n');

      // Interaction 1 — loading the solution lists its proof, announced by nobody.
      await provider.loadSolution(slnPath);
      const [row] = await expectProofs(provider, 'Ledger', ['Clamp.lean']);
      assert.equal(row?.resourceUri?.fsPath, nested);
      assert.equal(proofFolder(provider, 'Ledger.Tests'), undefined, 'no proofs, no folder');

      // Interaction 2 — a proof beside a project, then one beside another proof.
      writeFileWithDirs(path.join(tests, 'Owned.muro'), 'def owned : run Nat := 2\n');
      await expectProofs(provider, 'Ledger.Tests', ['Owned.muro']);
      writeFileWithDirs(path.join(ledger, 'proofs', 'Round.osp'), '// keep\n');
      await expectProofs(provider, 'Ledger', ['Clamp.lean', 'Round.osp']);

      // Interaction 3 — each deletion leaves the tree, down to no folder at all.
      fs.rmSync(nested);
      await expectProofs(provider, 'Ledger', ['Round.osp']);
      fs.rmSync(path.join(ledger, 'proofs'), { recursive: true });
      const gone = await pollUntilResult(
        async () => proofFolder(provider, 'Ledger'),
        (folder) => folder === undefined,
        POLL_MS,
      );
      assert.equal(gone, undefined, 'a deleted folder of proofs shows no Proofs folder');
      assert.deepEqual(proofRows(provider, 'Ledger.Tests')?.map(nodeLabel), ['Owned.muro']);
      const heard = announced.filter((file) => file.startsWith(scratch));
      assert.deepEqual(heard, [], 'no file event took part in any of this');
    } finally {
      vscode.Disposable.from(watcher, ...listeners).dispose();
      provider.clear();
      await files.update('watcherExclude', before, vscode.ConfigurationTarget.Workspace);
      fs.rmSync(scratch, { recursive: true, force: true });
    }
  });
});
