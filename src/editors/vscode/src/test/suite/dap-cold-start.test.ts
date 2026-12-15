// A launch whose runtime misses netcoredbg's startup wait.
//
// netcoredbg gives a launched .NET runtime five seconds to call back, then
// refuses `configurationDone` with E_FAIL (`0x80004005`) and the session dies
// before any breakpoint is bound. A cold machine misses that window: the first
// `dotnet` start on a CI runner (debug-breakpoints, PR #632) refused after
// exactly 5s, and the user's F5 ended with nothing but a raw HRESULT.
//
// Driven against the stub adapter, which refuses the first configurationDone
// it is ever sent, across respawns, exactly as a cold runtime does.
//
// Implements [DEBUG-ARCHITECTURE-ROUTER] "Adapter lifecycle" and
// [DEBUG-FEATURES-LAUNCH].
import * as assert from 'node:assert/strict';
import * as os from 'node:os';
import * as path from 'node:path';
import type { DapMessage } from '../../dap-emulate';
import { AdapterWire } from '../../dap-wire';
import { assertContainsAll, eq, pollUntilResult, shown } from './test-helpers';
import { COMMAND_MS } from './test-timeouts';
import { withDriver } from './debug-flow-kit';
import {
  BEHAVIOUR,
  STARTUP_REFUSAL,
  TEST_DEADLINE_MS,
  type WedgeDriver,
  useStub,
} from './dap-stub-kit';
import type { App } from '../../app.js';
import { testApp } from './app-kit.js';

const SOURCE = path.join(os.tmpdir(), 'ColdStart', 'Program.cs');

/** The VS Code handshake up to `configurationDone`, returning its answer. */
async function configure(driver: WedgeDriver, request: 'launch' | 'attach'): Promise<DapMessage> {
  eq((await driver.request('initialize')).success, true, 'the adapter is speaking DAP');
  const target =
    request === 'launch'
      ? { program: path.join(os.tmpdir(), 'ColdStart', 'ColdStart.dll') }
      : { processId: process.pid };
  eq((await driver.request(request, target)).success, true, `the ${request} is accepted`);
  const armed = await driver.request('setBreakpoints', {
    source: { path: SOURCE },
    breakpoints: [{ line: 3 }],
  });
  eq(armed.success, true, 'the breakpoint is accepted, pending the runtime');
  return await driver.request('configurationDone');
}

/** The commands each adapter process was sent, one list per spawn. */
function perProcess(driver: WedgeDriver): string[][] {
  return driver.commands().reduce<string[][]>((processes, entry) => {
    if (entry === 'spawn') return [...processes, []];
    processes.at(-1)?.push(entry);
    return processes;
  }, []);
}

/** Long enough for a second, unwanted respawn to have shown itself. */
async function settle(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, TEST_DEADLINE_MS * 2));
}

suite('An adapter whose launched runtime misses its startup wait', () => {
  const app = testApp();
  const start = useStub(app, 'sharplsp-coldstart-');

  test('the launch is made again by a fresh adapter and the client is answered once', () =>
    withDriver(start, BEHAVIOUR.coldStart, async (driver) => {
      const done = await configure(driver, 'launch');
      eq(done.success, true, 'the user is answered by the second attempt, not shown E_FAIL');
      eq(driver.answers('configurationDone').length, 1, 'one answer per request, never two');
      eq(driver.answers('launch').length, 1, 'the replayed launch answer is swallowed');
      eq(driver.answers('initialize').length, 1, 'the replayed initialize answer is swallowed');
      await settle();
      const processes = perProcess(driver);
      eq(processes.length, 2, 'exactly one fresh adapter replaced the refused one');
      assertContainsAll(
        (processes[1] ?? []).join(' '),
        ['initialize', 'launch', 'setBreakpoints', 'configurationDone'],
        'the fresh adapter is given the whole session again, breakpoints included',
      );
      eq(driver.events('terminated').length, 0, 'the refused adapter never ended the session');
      eq(driver.events('exited').length, 0, 'nor did its teardown reach the client');
    }));

  test('a runtime that never starts is refused to the client after one retry', () =>
    withDriver(start, BEHAVIOUR.coldStartAlways, async (driver) => {
      const done = await configure(driver, 'launch');
      eq(done.success, false, 'a second refusal is the truth and the client sees it');
      assertContainsAll(shown(done.message ?? ''), ['0x80004005'], 'the adapter refusal');
      eq(done.message, STARTUP_REFUSAL, 'the refusal is forwarded verbatim');
      await settle();
      eq(perProcess(driver).length, 2, 'one retry only: no respawn loop');
      eq(driver.answers('configurationDone').length, 1, 'one answer, the final refusal');
    }));

  test('an attach is never relaunched: there is no runtime the router started', () =>
    withDriver(start, BEHAVIOUR.coldStart, async (driver) => {
      const done = await configure(driver, 'attach');
      eq(done.success, false, 'an attach refusal is not a missed startup wait');
      eq(done.message, STARTUP_REFUSAL, 'forwarded as the adapter gave it');
      await settle();
      eq(perProcess(driver).length, 1, 'no fresh adapter for an attach');
    }));
});

const PEER_HEADER = [
  'let buf = Buffer.alloc(0);',
  'const pending = [];',
  'const write = (msg) => {',
  '  const body = JSON.stringify(msg);',
  "  process.stdout.write('Content-Length: ' + Buffer.byteLength(body) + '\\r\\n\\r\\n' + body);",
  '};',
  "process.stdin.on('data', (chunk) => {",
  '  buf = Buffer.concat([buf, chunk]);',
  '  for (;;) {',
  "    const end = buf.indexOf('\\r\\n\\r\\n');",
  '    if (end < 0) return;',
  "    const len = Number.parseInt(buf.subarray(0, end).toString('utf8').split('Content-Length: ')[1], 10);",
  '    const start = end + 4;',
  '    if (buf.length < start + len) return;',
  "    const msg = JSON.parse(buf.subarray(start, start + len).toString('utf8'));",
  '    buf = buf.subarray(start + len);',
].join('\n');

const FLUSH_ON_DISCONNECT = `
  for (const req of pending) {
    write({ type: 'response', request_seq: req.seq, command: req.command, success: true, body: {} });
  }
  write({ type: 'event', event: 'terminated', body: {} });
  write({ type: 'response', request_seq: msg.seq, command: 'disconnect', success: true, body: {} });
  process.exit(0);
`;

const CORRUPT_ON_DISCONNECT = `
  process.stdout.write('Garbage-Header: nope\\r\\n\\r\\n');
  setTimeout(() => {
    write({ type: 'response', request_seq: 3, command: 'setFunctionBreakpoints', success: true, body: {} });
    process.exit(0);
  }, 30);
`;

const DISCONNECT_REQ: DapMessage = {
  seq: 99,
  type: 'request',
  command: 'disconnect',
  arguments: {},
};
const CONFIG_DONE_REQ: DapMessage = {
  seq: 4,
  type: 'request',
  command: 'configurationDone',
  arguments: {},
};

interface RespawnWireHarness {
  readonly wire: AdapterWire;
  readonly frames: DapMessage[];
  readonly gone: (string | undefined)[];
  waitForSeq: (seq: number, label: string) => Promise<DapMessage[]>;
}

/** Tiny Node DAP peer with customizable `disconnect` handling for respawn tests. */
function respawnPeerScript(onDisconnect: string): string {
  return `${PEER_HEADER}
    if (msg.command === 'setFunctionBreakpoints') pending.push(msg);
    else if (msg.command === 'disconnect') { ${onDisconnect} }
    else write({ type: 'response', request_seq: msg.seq, command: msg.command, success: true, body: {} });
  }
});`;
}

function makeRespawnHost(frames: DapMessage[], gone: (string | undefined)[]) {
  return {
    onFrame: (frame: DapMessage) => frames.push(frame),
    onGone: (why: string | undefined) => gone.push(why),
    onUndeliverable: () => undefined,
    announcedTerminated: () => false,
    isClosed: () => false,
    isDisposed: () => false,
  };
}

function waitForResponseSeq(
  frames: DapMessage[],
  seq: number,
  label: string,
): Promise<DapMessage[]> {
  return pollUntilResult(
    async () => frames,
    (seen) => seen.some((f) => f.request_seq === seq),
    COMMAND_MS,
    25,
    label,
  );
}

async function withRespawnWire(
  app: App,
  onDisconnect: string,
  run: (harness: RespawnWireHarness) => Promise<void>,
): Promise<void> {
  const frames: DapMessage[] = [];
  const gone: (string | undefined)[] = [];
  const args = ['-e', respawnPeerScript(onDisconnect)];
  const wire = new AdapterWire(app, process.execPath, args, {}, makeRespawnHost(frames, gone));
  const waitForSeq = (seq: number, label: string): Promise<DapMessage[]> =>
    waitForResponseSeq(frames, seq, label);
  try {
    await run({ wire, frames, gone, waitForSeq });
  } finally {
    wire.dispose();
  }
}

function assertDrainedFrames({ frames, gone }: RespawnWireHarness, readyCount: number): void {
  const absent = (p: (f: DapMessage) => boolean, why: string): void => {
    eq(frames.some(p), false, why);
  };
  eq(readyCount, 1, 'onReady fires once when the replacement spawns');
  assert.ok(
    frames.some((f) => f.type === 'response' && f.request_seq === 3 && f.success === true),
    `late setFunctionBreakpoints response from outgoing child must be forwarded: ${JSON.stringify(frames)}`,
  );
  absent(
    (f) => f.type === 'event' && f.event === 'terminated',
    'outgoing child events must never leak into the replacement session',
  );
  absent(
    (f) => f.type === 'response' && f.request_seq === 99,
    'farewell disconnect response must stay suppressed',
  );
  eq(gone.length, 0, 'ordered respawn never reports child death');
}

suite('AdapterWire respawn drains in-flight responses', () => {
  const app = testApp();
  test('late outgoing responses are forwarded while outgoing events and farewell replies stay suppressed', async function () {
    this.timeout(COMMAND_MS * 2);
    let readyCount = 0;
    await withRespawnWire(app, FLUSH_ON_DISCONNECT, async (harness) => {
      harness.wire.write({
        seq: 3,
        type: 'request',
        command: 'setFunctionBreakpoints',
        arguments: {},
      });
      harness.wire.respawn([], DISCONNECT_REQ, () => {
        readyCount += 1;
      });
      harness.wire.write(CONFIG_DONE_REQ);
      await harness.waitForSeq(4, 'replacement adapter to answer queued configurationDone');
      assertDrainedFrames(harness, readyCount);
    });
  });

  test('corrupt header from an outgoing child detaches its drain listener without breaking the replacement', async function () {
    this.timeout(COMMAND_MS * 2);
    await withRespawnWire(
      app,
      CORRUPT_ON_DISCONNECT,
      async ({ wire, frames, gone, waitForSeq }) => {
        wire.respawn([], DISCONNECT_REQ);
        wire.write(CONFIG_DONE_REQ);
        await waitForSeq(
          4,
          'replacement adapter to answer queued configurationDone after corrupt outgoing output',
        );
        assert.equal(
          frames.some((f) => f.request_seq === 3),
          false,
          'corrupt header must detach stdout drain so later outgoing chunks are dropped',
        );
        eq(gone.length, 0, 'corrupt output on a dying child must not kill the replacement');
      },
    );
  });
});
