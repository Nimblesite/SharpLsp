// Implements [CONFIG-DEBUG-EXCEPTIONS] against a real F# project and netcoredbg.
import * as assert from 'node:assert/strict';
import { CAUGHT_TYPE, UNHANDLED_TYPE, MODE } from './debug-fixture-programs';
import { useDebuggee, debugTest } from './debug-suite-kit';
import { withRouter } from './debug-router-kit';
import { isRecord, recordList } from '../../dap-emulate';
import { comparablePath } from './test-helpers';
import { testApp } from './app-kit.js';

for (const language of ['fsharp', 'csharp'] as const) {
  suite(`Shared debugger policy on ${language}`, () => {
    const app = testApp();
    const debuggee = useDebuggee(`debug-policy-${language}-`, language);

    debugTest(
      'a framework exception can be inspected at the user boundary without losing exception details',
      debuggee,
      async () => {
        await withRouter(app, async (driver) => {
          const fixture = debuggee().fixture;
          await driver.launch(fixture, MODE.missingAssembly, {
            break_on: 'all',
            external_code: 'user-boundary',
          });
          const threadId = await driver.exceptionStop();
          const info = await driver.request('exceptionInfo', { threadId });
          const stack = (await driver.topStack(threadId)).body;
          const frames = recordList(stack.stackFrames);
          assert.equal(frames.length, 1);
          const source = frames[0]?.source;
          assert.ok(isRecord(source));
          assert.equal(comparablePath(String(source.path)), comparablePath(fixture.uri.fsPath));
          assert.deepEqual((await driver.request('exceptionInfo', { threadId })).body, info.body);
          assert.ok(Number(stack.totalFrames) >= 1);
        });
      },
    );

    debugTest(
      'all breaks on a caught exception and continue still reaches normal exit',
      debuggee,
      async () => {
        await withRouter(app, async (driver) => {
          await driver.launch(debuggee().fixture, MODE.caught, { break_on: 'all' });
          const threadId = await driver.exceptionStop();
          const info = await driver.request('exceptionInfo', { threadId });
          assert.ok(isRecord(info.body));
          assert.equal(info.body.breakMode, 'always');
          assert.equal(info.body.exceptionId, `CLR/${CAUGHT_TYPE}`);
          assert.equal((await driver.request('continue', { threadId })).success, true);
          assert.deepEqual((await driver.event('exited')).body, { exitCode: 0 });
        });
      },
    );

    debugTest(
      'ignored caught exceptions run to completion under break on all',
      debuggee,
      async () => {
        await withRouter(app, async (driver) => {
          await driver.launch(debuggee().fixture, MODE.caught, {
            break_on: 'all',
            ignore: [UNHANDLED_TYPE, CAUGHT_TYPE],
          });
          assert.deepEqual((await driver.event('exited')).body, { exitCode: 0 });
          await driver.event('terminated');
        });
      },
    );
  });
}
