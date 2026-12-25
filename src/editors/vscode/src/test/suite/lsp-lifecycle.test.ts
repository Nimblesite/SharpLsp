import * as assert from 'node:assert/strict';
import { execFileSync, execSync } from 'node:child_process';
import * as vscode from 'vscode';
import { type LanguageClient, State } from 'vscode-languageclient/node';
import { type SharpLspStatusBar } from '../../status.js';
import {
  closeAllEditors,
  findSharpLspBinary,
  openCSharpFile,
  waitForDocumentSymbols,
  assertContainsAll,
  openCSharpOutline,
  flattenSymbolNames,
} from './test-helpers';
import { COMMAND_MS, LSP_RESPONSE_MS, SERVER_RESTART_MS, SIDECAR_COLD_MS } from './test-timeouts';
import { useLspTestSuite } from './lsp-suite-kit';
import { requireExtensionExports } from './extension-manifest-kit';

interface LiveExtension {
  readonly getLspClient: () => LanguageClient | undefined;
  readonly statusBar?: SharpLspStatusBar;
}

/** What the running extension shows and talks through. */
function liveExtension(): LiveExtension {
  return requireExtensionExports('statusBar') as LiveExtension;
}

suite('LSP Lifecycle', () => {
  const tmpDir = useLspTestSuite('lifecycle-');

  // ── Restart ──────────────────────────────────────────────────

  test('sharplsp.restartServer restarts the LSP server', async function () {
    this.timeout(SERVER_RESTART_MS);

    // Open a file to ensure server is running.
    const { uri } = await openCSharpFile(
      tmpDir(),
      'restart-test.cs',
      'class Restart { void M() { } }',
    );
    await waitForDocumentSymbols(uri);

    // Restart the server.
    await vscode.commands.executeCommand('sharplsp.restartServer');

    // After restart, the server should come back and respond again.
    const symbols = await waitForDocumentSymbols(uri, SIDECAR_COLD_MS);
    assert.ok(symbols.length > 0, 'Server should respond to symbols after restart');
  });

  test('sharplsp.showOutput command executes without error', async function () {
    this.timeout(COMMAND_MS);
    // Should not throw.
    await vscode.commands.executeCommand('sharplsp.showOutput');
  });

  test('sharplsp.showTraceOutput command executes without error', async function () {
    this.timeout(COMMAND_MS);
    await vscode.commands.executeCommand('sharplsp.showTraceOutput');
  });

  // ── Status Bar ───────────────────────────────────────────────

  test('status bar item is visible after activation', async function () {
    this.timeout(COMMAND_MS);

    // An answered request means the server runs, so the bar must say so.
    await openCSharpOutline(tmpDir(), 'status.cs', 'class Status { }', SIDECAR_COLD_MS);

    const { statusBar } = liveExtension();
    assert.ok(statusBar, 'activation must put a status bar item up');
    assert.match(
      statusBar.text,
      /^\$\((flame|loading~spin)\) SharpLsp/,
      'a running server shows as running, or as loading its solution',
    );
    assert.notStrictEqual(statusBar.tooltip, '', 'hovering the item must explain it');
  });

  // ── File Cycling ─────────────────────────────────────────────

  test('opening and closing multiple C# files works', async function () {
    this.timeout(LSP_RESPONSE_MS + 5_000);

    // Open first file.
    const { uri: uri1 } = await openCSharpFile(
      tmpDir(),
      'cycle1.cs',
      'class Cycle1 { void A() { } }',
    );
    const symbols1 = await waitForDocumentSymbols(uri1);
    assert.ok(symbols1.length > 0, 'File 1 should produce symbols');

    await closeAllEditors();

    // Open second file.
    const { uri: uri2 } = await openCSharpFile(
      tmpDir(),
      'cycle2.cs',
      'class Cycle2 { void B() { } }',
    );
    const symbols2 = await waitForDocumentSymbols(uri2);
    assert.ok(symbols2.length > 0, 'File 2 should produce symbols');
    assert.ok(
      flattenSymbolNames(symbols2).includes('Cycle2'),
      'File 2 symbols should contain Cycle2',
    );

    await closeAllEditors();

    // Open third file.
    const { uri: uri3 } = await openCSharpFile(
      tmpDir(),
      'cycle3.cs',
      'class Cycle3 { void C() { } }',
    );
    const symbols3 = await waitForDocumentSymbols(uri3);
    assert.ok(symbols3.length > 0, 'File 3 should produce symbols');
  });

  test('multiple files open simultaneously get independent symbols', async function () {
    this.timeout(LSP_RESPONSE_MS + 5_000);

    const { uri: uriA } = await openCSharpFile(tmpDir(), 'simA.cs', 'class Alpha { void X() { } }');

    const { uri: uriB } = await openCSharpFile(tmpDir(), 'simB.cs', 'class Beta { void Y() { } }');

    const symbolsA = await waitForDocumentSymbols(uriA);
    const symbolsB = await waitForDocumentSymbols(uriB);

    const namesA = flattenSymbolNames(symbolsA);
    const namesB = flattenSymbolNames(symbolsB);

    assert.ok(namesA.includes('Alpha'), 'File A should contain Alpha');
    assert.ok(namesB.includes('Beta'), 'File B should contain Beta');
    assert.ok(!namesA.includes('Beta'), 'File A should NOT contain Beta');
    assert.ok(!namesB.includes('Alpha'), 'File B should NOT contain Alpha');
  });

  // ── Error Recovery ───────────────────────────────────────────

  test('server handles rapid file open/close gracefully', async function () {
    this.timeout(LSP_RESPONSE_MS + 5_000);

    // Rapidly open and close several files.
    for (let i = 0; i < 5; i++) {
      await openCSharpFile(tmpDir(), `rapid${i}.cs`, `class Rapid${i} { }`);
      await closeAllEditors();
    }

    // Now open a file and verify the server still works.
    const { symbols } = await openCSharpOutline(
      tmpDir(),
      'after-rapid.cs',
      'class AfterRapid { void M() { } }',
    );
    assert.ok(symbols.length > 0, 'Server should still respond after rapid open/close');
  });

  // ── Unexpected Server Death → Auto-Restart (issue #8) ────────
  //
  // GitHub #8: the language server was killed out from under the client
  // (transient extension-host restart, or `make install-rust` replacing the
  // binary on disk mid-session). VS Code's DEFAULT error handler reported the
  // close as "SIGKILL" and popped a modal instead of silently recovering,
  // leaving the extension disconnected. The fix (client.ts `makeErrorHandler`)
  // returns `CloseAction.Restart` with `handled: true` for up to 5 unexpected
  // closes. This test SIGKILLs the real server process and asserts the client
  // recovers on its own — WITHOUT any `restartServer` command.
  test('unexpected SIGKILL of the server auto-recovers without manual restart', async function () {
    this.timeout(SERVER_RESTART_MS);

    // Resolve the exact staged server binary the extension launched. Matching
    // this precise path (not a bare `sharplsp` basename) guarantees we only ever
    // kill the test host's own server — never a `sharplsp` a developer happens
    // to be running elsewhere on the machine.
    const serverBinary = findSharpLspBinary();
    assert.ok(serverBinary, 'Test host must resolve a staged sharplsp binary');

    // Confirm the server is up and serving before we kill it.
    const { uri } = await openCSharpFile(
      tmpDir(),
      'sigkill-recovery.cs',
      'class BeforeKill { void M() { } }',
    );
    await waitForDocumentSymbols(uri);

    // Kill every running server process launched from that exact binary (NOT the
    // sidecars, which run as `sharplsp-sidecar-*` / `dotnet`). This reproduces
    // the exact #8 scenario: the server dies out from under the client.
    const killed = killLspServerProcesses(serverBinary);
    assert.ok(killed > 0, 'Expected at least one running sharplsp server process to kill');

    // Do NOT invoke sharplsp.restartServer — recovery must come purely from the
    // client's error handler. The recovery path is: kill → connection close →
    // the handler's CloseAction.Restart → respawn → re-sync the open document.
    const symbols = await waitForDocumentSymbols(uri, SIDECAR_COLD_MS);
    assert.ok(
      symbols.length > 0,
      'Client must auto-restart the server and serve symbols again after an unexpected SIGKILL',
    );
  });

  // ── Double Restart ─────────────────────────────────────────

  test('restarting twice in succession does not crash', async function () {
    this.timeout(SERVER_RESTART_MS);

    const { uri } = await openCSharpFile(
      tmpDir(),
      'double-restart.cs',
      'class DoubleRestart { void M() { } }',
    );
    await waitForDocumentSymbols(uri, SIDECAR_COLD_MS);

    // First restart.
    await vscode.commands.executeCommand('sharplsp.restartServer');
    await waitForDocumentSymbols(uri, SIDECAR_COLD_MS);

    // Second restart.
    await vscode.commands.executeCommand('sharplsp.restartServer');
    const symbols = await waitForDocumentSymbols(uri, SIDECAR_COLD_MS);
    assert.ok(symbols.length > 0, 'Server should respond after double restart');
  });

  // ── Restart With Different Content ─────────────────────────

  test('restart preserves ability to handle new files', async function () {
    this.timeout(SERVER_RESTART_MS);

    // Start with one file.
    const { uri: uri1 } = await openCSharpFile(
      tmpDir(),
      'before-restart.cs',
      'class BeforeRestart { }',
    );
    await waitForDocumentSymbols(uri1, SIDECAR_COLD_MS);

    await vscode.commands.executeCommand('sharplsp.restartServer');

    // After restart, open a NEW file.
    await closeAllEditors();
    const { uri: uri2 } = await openCSharpFile(
      tmpDir(),
      'after-restart.cs',
      'class AfterRestart { void NewMethod() { } }',
    );
    const symbols = await waitForDocumentSymbols(uri2, SIDECAR_COLD_MS);
    const names = flattenSymbolNames(symbols);
    assertContainsAll(names, ['AfterRestart', 'NewMethod'], 'New file');
  });

  // ── Large File Handling ────────────────────────────────────

  test('server handles a file with many declarations', async function () {
    // Runs directly after the restart tests above, so its first request pays
    // their cold start ([DIST-CI-VSIX-SHARDS-TIMEOUTS]).
    this.timeout(SERVER_RESTART_MS);

    // Generate a file with 20 methods.
    const methods = Array.from(
      { length: 20 },
      (_, i) => `    public void Method${i}() { var x${i} = ${i}; }`,
    ).join('\n');
    const content = `namespace BigFile {\n  public class BigClass {\n${methods}\n  }\n}`;

    const { symbols } = await openCSharpOutline(tmpDir(), 'big.cs', content, SIDECAR_COLD_MS);
    const names = flattenSymbolNames(symbols);

    assert.ok(names.includes('BigClass'), 'Should find BigClass');
    // Verify at least some methods are found.
    assertContainsAll(names, ['Method0', 'Method19'], 'Should find');
    assert.ok(names.length >= 21, `Expected ≥21 symbols, got ${names.length}`);
  });

  // ── Empty File ─────────────────────────────────────────────

  test('server handles empty file without crashing', async function () {
    this.timeout(LSP_RESPONSE_MS + 5_000);

    const { uri } = await openCSharpFile(tmpDir(), 'empty.cs', '');

    // Should not crash; may return null or empty array.
    const result = await vscode.commands.executeCommand<vscode.DocumentSymbol[]>(
      'vscode.executeDocumentSymbolProvider',
      uri,
    );
    const count = result?.length ?? 0;
    assert.strictEqual(count, 0, 'Empty file should produce zero symbols');
  });

  // ── Malformed File ─────────────────────────────────────────

  test('server handles malformed C# without crashing', async function () {
    this.timeout(LSP_RESPONSE_MS + 5_000);

    const client = liveExtension().getLspClient();
    assert.ok(client, 'the language client must be running');
    // The client restarts a server that died, so a crash only shows as a change of state.
    const states: string[] = [];
    const watching = client.onDidChangeState(({ newState }) => states.push(State[newState]));
    try {
      const { uri } = await openCSharpFile(
        tmpDir(),
        'malformed.cs',
        'class { this is not valid C# code }{{{',
      );
      await vscode.commands.executeCommand<vscode.DocumentSymbol[]>(
        'vscode.executeDocumentSymbolProvider',
        uri,
      );
      const next = await openCSharpOutline(
        tmpDir(),
        'after-malformed.cs',
        'class Survivor { void Answers() { } }',
        LSP_RESPONSE_MS,
      );
      assertContainsAll(
        flattenSymbolNames(next.symbols),
        ['Survivor', 'Answers'],
        'the next file must still be answered',
      );
      assert.deepStrictEqual(states, [], 'the server must not stop or restart on malformed code');
    } finally {
      watching.dispose();
    }
  });
});

// ── Helpers ──────────────────────────────────────────────────────

/**
 * `[pid, executablePath]` for every running process, on every host platform.
 *
 * `ps` prints the full command line, so the executable is its first
 * whitespace-delimited field. Windows has no `ps`; `Get-CimInstance
 * Win32_Process` is the supported replacement for the removed `wmic` and yields
 * the executable path on its own — which matters, because Windows program paths
 * routinely contain spaces and could not be recovered by splitting a command
 * line. Processes whose path cannot be read (privileged, or exited mid-query)
 * project to a bare pid and are skipped by the no-separator check.
 */
function runningProcesses(): [number, string][] {
  const listing =
    process.platform === 'win32'
      ? execFileSync(
          'powershell',
          [
            '-NoProfile',
            '-NonInteractive',
            '-Command',
            'Get-CimInstance Win32_Process | ForEach-Object { "$($_.ProcessId) $($_.ExecutablePath)" }',
          ],
          { encoding: 'utf8' },
        )
      : execSync('ps -ax -o pid=,command=', { encoding: 'utf8' });

  const processes: [number, string][] = [];
  for (const line of listing.split('\n')) {
    const trimmed = line.trim();
    const firstSpace = trimmed.indexOf(' ');
    if (firstSpace < 0) continue;
    const pid = Number.parseInt(trimmed.slice(0, firstSpace), 10);
    if (Number.isNaN(pid)) continue;
    const rest = trimmed.slice(firstSpace + 1);
    processes.push([pid, process.platform === 'win32' ? rest : (rest.split(' ')[0] ?? '')]);
  }
  return processes;
}

/** Compare executable paths using the host filesystem's case sensitivity. */
function isSameExecutable(candidate: string, target: string): boolean {
  return process.platform === 'win32'
    ? candidate.toLowerCase() === target.toLowerCase()
    : candidate === target;
}

/**
 * Force-kill every running language-server process launched from `binaryPath`
 * and return how many were killed. Matches the exact executable path so it
 * targets the test host's own server only — the sidecars run as
 * `sharplsp-sidecar-csharp` / `-fsharp` or `dotnet` (distinct executables) and
 * are left alone, as is any `sharplsp` a developer is running from a different
 * location.
 */
function killLspServerProcesses(binaryPath: string): number {
  let killed = 0;
  for (const [pid, executable] of runningProcesses()) {
    if (!isSameExecutable(executable, binaryPath)) continue;
    try {
      // Node maps SIGKILL to TerminateProcess on Windows: uncatchable there too,
      // so the server dies without a chance to shut down cleanly — which is
      // exactly the #8 scenario being reproduced.
      process.kill(pid, 'SIGKILL');
      killed += 1;
    } catch {
      // Process already exited between listing and kill — fine.
    }
  }
  return killed;
}
