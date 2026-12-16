// A stop's logical stack is cached only once its reconstruction settles: a
// walk that failed or found nothing is retried by the next `stackTrace`, so one
// transient adapter failure never pins the physical stack for the rest of the
// stop (GitHub #519). Implements [DEBUG-FEATURES-STACK-ASYNC].
import * as assert from 'node:assert/strict';
import { isRecord, recordList, type DapMessage } from '../../dap-emulate';
import { HandleNamespace } from '../../dap-namespace';
import { StackDelivery, type StackHost } from '../../dap-stack';
import type { App } from '../../app.js';
import { testApp } from './app-kit.js';

/** The paused async method's physical frame, as netcoredbg names it. */
const LEAF = 'StepTarget.Program.<LeafAsync>d__0.MoveNext()';

/** User code under the launch root, so Just My Code keeps the frame. */
const USER_SOURCE = { name: 'Program.cs', path: '/work/Program.cs' };

/** The paused activation's slot in the runtime's registry of suspended methods. */
const SLOTS = 'System.Threading.Tasks.Task.s_currentActiveTasks';
const LEAF_TASK = `${SLOTS}._entries[0].value`;
const MIDDLE_TASK = `${SLOTS}._entries[1].value`;

/** How netcoredbg renders the box of one suspended `method`. */
const boxOf = (method: string): string =>
  `{System.Runtime.CompilerServices.AsyncTaskMethodBuilder<int>.AsyncStateMachineBox<StepTarget.Program.<${method}>d__0>}`;

/** A heap where `LeafAsync` is awaited by `MiddleAsync`, which `Main` blocks on. */
const AWAITED_HEAP: ReadonlyMap<string, string> = new Map([
  [SLOTS, '{System.Collections.Generic.Dictionary<int, System.Threading.Tasks.Task>}'],
  [`${SLOTS}._entries[0].key`, '1'],
  [LEAF_TASK, boxOf('LeafAsync')],
  [`${LEAF_TASK}.StateMachine`, '{StepTarget.Program.<LeafAsync>d__0}'],
  [`${LEAF_TASK}.m_continuationObject`, '{System.Action}'],
  [`${LEAF_TASK}.m_continuationObject._target`, boxOf('MiddleAsync')],
  [`${LEAF_TASK}.m_continuationObject._target.m_taskId`, '2'],
  [`${SLOTS}._entries[1].key`, '2'],
  [MIDDLE_TASK, boxOf('MiddleAsync')],
  [`${MIDDLE_TASK}.StateMachine`, '{StepTarget.Program.<MiddleAsync>d__0}'],
  [`${MIDDLE_TASK}.m_continuationObject`, '{System.Threading.Tasks.Task.SetOnInvokeMres}'],
]);

/** A stand-in adapter: arming succeeds, and only `heap` can be read. */
class HeapAdapter implements StackHost {
  public readonly requests: string[] = [];
  private readonly answered: DapMessage[] = [];
  private waiting: (() => void) | undefined;

  /** `refusals` counts the reads of each expression to refuse before answering it. */
  constructor(
    private readonly heap: ReadonlyMap<string, string> = new Map(),
    private readonly refusals = new Map<string, number>(),
  ) {}

  public request(command: string, args: Record<string, unknown>): Promise<DapMessage> {
    this.requests.push(command);
    const body = command === 'evaluate' ? this.read(String(args.expression)) : this.stack(command);
    const refused = body === undefined || command === 'variables';
    return Promise.resolve({ type: 'response', command, success: !refused, body: body ?? {} });
  }

  private stack(command: string): Record<string, unknown> {
    const frames = [{ id: 1, name: LEAF, line: 7, column: 1, source: USER_SOURCE }];
    return command === 'stackTrace' ? { stackFrames: frames, totalFrames: 1 } : {};
  }

  /** One heap read, or undefined when the adapter refuses it. */
  private read(expression: string): Record<string, unknown> | undefined {
    const left = this.refusals.get(expression) ?? 0;
    if (left > 0) this.refusals.set(expression, left - 1);
    const result = this.heap.get(expression);
    return left > 0 || result === undefined ? undefined : { result, variablesReference: 0 };
  }

  /** The method each frame of the latest stack answer names, innermost first. */
  public methods(): string[] {
    const body = this.answered.at(-1)?.body;
    return (isRecord(body) ? recordList(body.stackFrames) : []).map((frame) => String(frame.name));
  }

  public emit(message: DapMessage): void {
    if (message.command !== 'stackTrace') return;
    this.answered.push(message);
    this.waiting?.();
  }

  public respondTo(): void {
    // The router answers nothing else of the client's in these interactions.
  }

  /** Resolves once `count` stack answers have reached the client. */
  public async answers(count: number): Promise<void> {
    while (this.answered.length < count) {
      await new Promise<void>((resolve) => (this.waiting = resolve));
    }
  }

  /** How many heap reads the walks have asked for so far. */
  public walks(): number {
    return this.requests.filter((command) => command === 'evaluate').length;
  }
}

function stopped(reason: string): DapMessage {
  return { type: 'event', event: 'stopped', body: { reason, threadId: 1 } };
}

function stackResponse(): DapMessage {
  const stackFrames = [{ id: 1, name: LEAF, line: 7, column: 1, source: USER_SOURCE }];
  return { type: 'response', command: 'stackTrace', success: true, body: { stackFrames } };
}

/** Let the router's queued work run. */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 5; turn += 1) await new Promise((resolve) => setImmediate(resolve));
}

/** Pause in `LeafAsync` with async debugging switched on. */
async function pausedInLeaf(app: App, adapter: HeapAdapter): Promise<StackDelivery> {
  const delivery = new StackDelivery(app, adapter, new HandleNamespace(app));
  delivery.onLaunch({ cwd: '/work' });
  assert.ok(delivery.interceptStop(stopped('entry')), 'the injected entry stop arms the registry');
  await settle();
  assert.ok(adapter.requests.includes('setExpression'), 'async debugging is switched on');
  delivery.interceptStop(stopped('breakpoint'));
  return delivery;
}

/** The logical stack of the paused activation and its caller. */
const LOGICAL = ['StepTarget.Program.LeafAsync()', 'StepTarget.Program.MiddleAsync()'];

suite('DAP router — async stack reconstruction retries', () => {
  const app = testApp();
  test('a walk that recovered nothing is walked again by the next stackTrace', async () => {
    const adapter = new HeapAdapter();
    const delivery = await pausedInLeaf(app, adapter);
    delivery.deliver(stackResponse(), { threadId: 1 });
    await adapter.answers(1);
    const first = adapter.walks();
    assert.ok(first > 0, 'the first stackTrace walks the heap');

    delivery.deliver(stackResponse(), { threadId: 1 });
    await adapter.answers(2);
    assert.ok(
      adapter.walks() > first,
      'the unsettled walk is retried, never served from the cache',
    );
  });

  // A stalled evaluation costs netcoredbg 5 s and reads as `The name
  // 'value.m_continuationObject' does not exist`, while every read after it answers.
  for (const refused of [
    `${LEAF_TASK}.m_continuationObject`,
    `${LEAF_TASK}.m_continuationObject._target`,
    `${LEAF_TASK}.m_continuationObject._target.m_taskId`,
  ]) {
    const field = refused.split('.').at(-1);
    test(`a caller whose ${String(field)} read is refused once still shows in the first answer`, async () => {
      const adapter = new HeapAdapter(AWAITED_HEAP, new Map([[refused, 1]]));
      const delivery = await pausedInLeaf(app, adapter);
      delivery.deliver(stackResponse(), { threadId: 1 });
      await adapter.answers(1);
      assert.deepEqual(adapter.methods(), LOGICAL, 'one refused read never hides the caller');

      const walked = adapter.walks();
      delivery.deliver(stackResponse(), { threadId: 1 });
      await adapter.answers(2);
      assert.deepEqual(adapter.methods(), LOGICAL, 'and the next answer is the same');
      assert.equal(adapter.walks(), walked, 'served from the cache: the walk settled');
    });

    test(`a ${String(field)} read refused throughout one walk is read again by the next`, async () => {
      const adapter = new HeapAdapter(AWAITED_HEAP, new Map([[refused, 2]]));
      const delivery = await pausedInLeaf(app, adapter);
      delivery.deliver(stackResponse(), { threadId: 1 });
      await adapter.answers(1);
      assert.deepEqual(adapter.methods(), LOGICAL.slice(0, 1), 'the paused frame still shows');

      delivery.deliver(stackResponse(), { threadId: 1 });
      await adapter.answers(2);
      assert.deepEqual(adapter.methods(), LOGICAL, 'a refusal is never cached as "no caller"');
    });
  }

  test('a method nothing awaits yet settles without a second walk', async () => {
    const heap = new Map([...AWAITED_HEAP, [`${LEAF_TASK}.m_continuationObject`, 'null']]);
    const adapter = new HeapAdapter(heap);
    const delivery = await pausedInLeaf(app, adapter);
    delivery.deliver(stackResponse(), { threadId: 1 });
    await adapter.answers(1);
    const walked = adapter.walks();
    assert.deepEqual(adapter.methods(), LOGICAL.slice(0, 1), 'only the paused frame');
    delivery.deliver(stackResponse(), { threadId: 1 });
    await adapter.answers(2);
    assert.equal(adapter.walks(), walked, 'an unhooked continuation is an answer, not a refusal');
  });

  test('a continuation wrapped deeper than the hop budget settles without a second walk', async () => {
    const heap = new Map(AWAITED_HEAP);
    let path = `${LEAF_TASK}.m_continuationObject`;
    for (let hop = 0; hop < 6; hop += 1) {
      heap.set(path, '{System.Action}');
      heap.set(
        `${path}._target`,
        '{System.Runtime.CompilerServices.AsyncMethodBuilderCore.ContinuationWrapper}',
      );
      path = `${path}._target._continuation`;
    }
    heap.set(path, '{System.Action}');
    const adapter = new HeapAdapter(heap);
    const delivery = await pausedInLeaf(app, adapter);
    delivery.deliver(stackResponse(), { threadId: 1 });
    await adapter.answers(1);
    const walked = adapter.walks();
    assert.ok(walked > 0, 'the heap was walked');
    assert.deepEqual(adapter.methods(), LOGICAL.slice(0, 1), 'only the paused frame');
    delivery.deliver(stackResponse(), { threadId: 1 });
    await adapter.answers(2);
    assert.equal(
      adapter.walks(),
      walked,
      'walking again reaches the same budget: nothing to retry',
    );
  });
});
