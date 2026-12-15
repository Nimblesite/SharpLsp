// Implements [DEBUG-FEATURES-EXCEPTIONS] and [DEBUG-FEATURES-STEPPING].
import * as assert from 'node:assert/strict';
import { MODE } from './debug-fixture-programs';
import { useDebuggee, debugTest } from './debug-suite-kit';
import { withRouter } from './debug-router-kit';
import { isRecord } from '../../dap-emulate';
import { testApp } from './app-kit.js';

suite('Debug terminal exception visibility', () => {
  const app = testApp();
  const debuggee = useDebuggee('debug-terminal-fs-', 'fsharp');

  debugTest(
    'Just My Code and exclusions preserve genuinely unhandled framework exceptions',
    debuggee,
    async () => {
      await withRouter(app, async (driver) => {
        await driver.launch(debuggee().fixture, MODE.missingAssembly, {
          break_on: 'all',
          just_my_code: true,
          ignore: ['System.IO.FileNotFoundException'],
        });
        const threadId = await driver.exceptionStop();
        const info = await driver.request('exceptionInfo', { threadId });
        assert.ok(isRecord(info.body));
        assert.equal(info.body.breakMode, 'unhandled');
        assert.equal(info.body.exceptionId, 'CLR/System.IO.FileNotFoundException');
        assert.match(String(info.body.description), /FileNotFoundException/);
        assert.ok(isRecord(info.body.details));
        assert.equal(info.body.details.fullTypeName, 'System.IO.FileNotFoundException');
        assert.deepEqual((await driver.request('exceptionInfo', { threadId })).body, info.body);
      });
    },
  );
});
