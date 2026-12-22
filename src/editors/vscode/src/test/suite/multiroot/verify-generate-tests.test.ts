/**
 * Generating C# tests as a user does, with the real host and generator: a library without
 * xUnit is never given a file it cannot compile, and the message says where the tests went
 * or what they need. It needs a workspace no project encloses, which the single-folder
 * fixture is not: its root project covers every folder beneath it. Implements [VERIFY-UI-GENERATE-TESTS] (#742).
 */
import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { CMD_VERIFY_GENERATE_TESTS } from '../../../constants.js';
import { fetchVerifierCapabilities } from '../../../proof-files.js';
import { liveApp } from '../app-kit.js';
import { removeDirRecursive, requireWorkspaceRoot } from '../test-helpers';
import { DOTNET_CLI_MS } from '../test-timeouts';
import { installUiStubs, type PromptLog } from '../ui-stubs';

const SDK = '<Project Sdk="Microsoft.NET.Sdk">';
const TESTS = `${SDK}<ItemGroup><PackageReference Include="xunit" Version="2.9.3" /><ProjectReference Include="..\\Orders\\Orders.csproj" /></ItemGroup></Project>\n`;
const BOOK =
  'def keep : run Π (%1 value : Nat) → Nat :=\n  λ (%1 value : Nat) → value\n\ndef keep-unchanged : evidence {keep 1 ≡ 1 : Nat} := refl\n';

suite('Generate C# tests [VERIFY-UI-GENERATE-TESTS] (#742)', () => {
  let root = '';

  setup(() => {
    root = fs.mkdtempSync(path.join(requireWorkspaceRoot(), 'verify-generate-'));
  });

  teardown(() => {
    removeDirRecursive(root);
  });

  function write(name: string, text: string): string {
    const file = path.join(root, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text, 'utf8');
    return file;
  }

  async function generate(proof: string, kind: 'CSharp' | 'FSharp'): Promise<PromptLog> {
    const stubs = installUiStubs();
    try {
      await vscode.commands.executeCommand(CMD_VERIFY_GENERATE_TESTS, {
        file_path: proof,
        target_language: { kind },
      });
      return stubs.log;
    } finally {
      stubs.restore();
    }
  }

  function sources(): readonly string[] {
    return fs
      .readdirSync(root, { recursive: true })
      .map((name) => String(name).replaceAll('\\', '/'))
      .filter((name) => /\.(cs|fs)$/.test(name))
      .sort();
  }

  test('refuses a library without xUnit, then writes into the test project that references it', async function () {
    this.timeout(DOTNET_CLI_MS);
    const app = await liveApp();
    const client = app.client.peek();
    assert.ok(client, 'the server is running');
    const muro = (await fetchVerifierCapabilities(app, client)).find(({ id }) => id === 'muro');
    assert.ok(muro, 'the host lists the generator');
    if (muro.install === 'unsupported') {
      assert.match(muro.install_hint, /has no build for/);
      return;
    }
    write('Orders/Orders.csproj', `${SDK}</Project>\n`);
    const proof = write('Orders/proofs/Orders.muro', BOOK);

    // Interaction 1: nowhere to put them, so the user hears what is needed and nothing is written.
    const refused = await generate(proof, 'CSharp');
    assert.equal(refused.errorMessages.length, 1);
    assert.match(refused.errorMessages[0] ?? '', /Orders\.csproj does not reference xUnit/);
    assert.match(refused.errorMessages[0] ?? '', /Add an xUnit test project/);
    assert.deepEqual([refused.infoMessages, sources()], [[], []]);

    // Interaction 2: with a test project the same command succeeds and names the file.
    write('Orders.Tests/Orders.Tests.csproj', TESTS);
    const written = await generate(proof, 'CSharp');
    assert.deepEqual([written.errorMessages, sources()], [[], ['Orders.Tests/OrdersTests.cs']]);
    assert.equal(written.infoMessages.length, 1);
    assert.match(
      written.infoMessages[0] ?? '',
      /^Generated C# tests from proof: .*Orders\.Tests[\\/]OrdersTests\.cs\.$/,
    );

    // Interaction 3: F# compiles only what a project lists, so its tests stay beside the proof.
    const fsharp = await generate(proof, 'FSharp');
    assert.deepEqual(fsharp.errorMessages, []);
    assert.match(fsharp.infoMessages[0] ?? '', /proofs[\\/]OrdersTests\.fs\.$/);
    assert.deepEqual(sources(), ['Orders.Tests/OrdersTests.cs', 'Orders/proofs/OrdersTests.fs']);
  });
});
