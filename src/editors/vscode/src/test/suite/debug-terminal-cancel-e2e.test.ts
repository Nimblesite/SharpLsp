// Implements [DEBUG-FEATURES-LAUNCH-OUTPUT]: Stop cancels a pending terminal launch.
import * as assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { isRecord, type DapMessage } from '../../dap-emulate';
import { signalChild } from '../../child-signal';
import { MODE } from './debug-fixture-programs';
import { LiveRouter } from './debug-router-kit';
import { useDebuggee, debugTest } from './debug-suite-kit';
import { pollUntilResult } from './test-helpers';
import { DEBUG_SESSION_MS } from './test-timeouts';
import { testApp } from './app-kit.js';

/** The actual terminal request emitted by the live adapter router. */
function terminalRequest(driver: LiveRouter): DapMessage {
  const request = driver.traffic().find((message) => message.command === 'runInTerminal');
  assert.ok(request, 'the real router asked this client to start a terminal');
  return request;
}

/** A cancelled launch ends once and never starts a replacement program. */
function assertCancelledSession(driver: LiveRouter): void {
  assert.equal(driver.traffic().filter((message) => message.event === 'terminated').length, 1);
  assert.equal(
    driver.traffic().filter((message) => message.event === 'process').length,
    0,
    'a late terminal response must not launch a new program after Stop',
  );
}

for (const language of ['fsharp', 'csharp'] as const) {
  suite(`Pending terminal cancellation — ${language}`, () => {
    const app = testApp();
    const debuggee = useDebuggee(`debug-cancel-${language}-`, language);
    // VS Code sends function then exception breakpoints before configurationDone;
    // each one arriving during the respawn is owed exactly one answer.
    for (const configureFirst of [
      [],
      ['setExceptionBreakpoints'],
      ['setFunctionBreakpoints', 'setExceptionBreakpoints'],
    ]) {
      debugTest(
        `terminal fallback answers configuration received during respawn exactly once (first: ${configureFirst.join(', ') || 'none'})`,
        debuggee,
        async () => {
          const driver = new LiveRouter(app);
          const { fixture } = debuggee();
          try {
            await driver.request('initialize', { supportsRunInTerminalRequest: true });
            await driver.event('initialized');
            await driver.request('launch', {
              program: fixture.dll,
              cwd: fixture.dir,
              args: [MODE.wait],
              console: 'integratedTerminal',
            });
            const reverse = terminalRequest(driver);
            // VS Code configures while the terminal request is still unanswered.
            const configuring = configureFirst.map((command) =>
              driver.request(
                command,
                command === 'setFunctionBreakpoints' ? { breakpoints: [] } : { filters: [] },
              ),
            );
            // Windows returns success=true with no attachable processId (shellProcessId only);
            // POSIX falls back the same way when the response carries no pid.
            driver.answerReverse(
              reverse,
              configureFirst.length === 2,
              configureFirst.length === 2 ? {} : undefined,
            );
            for (const [index, answer] of (await Promise.all(configuring)).entries()) {
              const command = configureFirst[index] ?? '';
              assert.equal(
                answer.success,
                true,
                `${command} during respawn: ${JSON.stringify(answer)}`,
              );
            }
            const configured = await driver.request('configurationDone');
            assert.equal(configured.success, true, JSON.stringify(configured));
            const pid = await driver.launchedPid();
            assert.ok(pid > 0);
            assert.equal((await driver.request('threads')).success, true);
            const answers = driver
              .traffic()
              .filter(
                (message) => message.type === 'response' && message.command === 'configurationDone',
              );
            assert.equal(
              answers.length,
              1,
              'configuration is sent and answered once across the adapter replacement',
            );
            for (const command of configureFirst) {
              const replies = driver
                .traffic()
                .filter((message) => message.type === 'response' && message.command === command);
              assert.equal(replies.length, 1, `${command} is answered once across the replacement`);
            }
            assert.equal(
              (await driver.request('disconnect', { terminateDebuggee: true })).success,
              true,
            );
          } finally {
            driver.dispose();
          }
        },
      );
    }
    for (const console of ['externalTerminal', 'integratedTerminal']) {
      for (const command of ['terminate', 'disconnect']) {
        debugTest(`${command} ends ${console} before its client responds`, debuggee, async () => {
          const driver = new LiveRouter(app);
          const { fixture } = debuggee();
          try {
            assert.equal(
              (
                await driver.request('initialize', {
                  adapterID: 'coreclr',
                  supportsRunInTerminalRequest: true,
                })
              ).success,
              true,
            );
            await driver.event('initialized');
            assert.equal(
              (
                await driver.request('launch', {
                  program: fixture.dll,
                  cwd: fixture.dir,
                  args: [MODE.wait],
                  console,
                })
              ).success,
              true,
            );
            const reverse = terminalRequest(driver);
            assert.ok(isRecord(reverse.arguments));
            assert.equal(
              reverse.arguments.kind,
              console === 'externalTerminal' ? 'external' : 'integrated',
            );

            assert.equal(
              (await driver.request(command, { terminateDebuggee: true })).success,
              true,
            );
            assert.equal(
              (await driver.event('terminated')).event,
              'terminated',
              'Stop must end the session even when runInTerminal has not answered',
            );
            driver.answerReverse(reverse, false);
            assert.equal((await driver.request('disconnect')).success, true);
            assert.deepEqual((await driver.request('threads')).body, { threads: [] });
            assertCancelledSession(driver);
          } finally {
            driver.dispose();
          }
        });
      }
    }

    debugTest(
      'a late terminal PID is ended without resurrecting a disposed session',
      debuggee,
      async () => {
        const driver = new LiveRouter(app);
        const { fixture } = debuggee();
        const child = spawn('dotnet', [fixture.dll, MODE.wait], {
          cwd: fixture.dir,
          stdio: 'ignore',
        });
        try {
          await once(child, 'spawn');
          assert.ok(child.pid && child.pid > 0, 'this client owns a real fixture process');
          await driver.request('initialize', { supportsRunInTerminalRequest: true });
          await driver.request('launch', { program: fixture.dll, console: 'integratedTerminal' });
          const reverse = terminalRequest(driver);
          await driver.request('terminate');
          await driver.event('terminated');
          driver.dispose();
          assert.equal(
            child.exitCode,
            null,
            'the client has not yet identified its running process',
          );
          assert.equal(child.signalCode, null);
          driver.answerReverse(
            reverse,
            true,
            process.platform === 'win32' ? { processId: child.pid } : { shellProcessId: child.pid },
          );
          await pollUntilResult(
            async () => child.exitCode !== null || child.signalCode !== null,
            (ended) => ended,
            DEBUG_SESSION_MS,
            20,
          );
          assertCancelledSession(driver);
        } finally {
          signalChild(child, 'SIGKILL');
          driver.dispose();
        }
      },
    );
  });
}
