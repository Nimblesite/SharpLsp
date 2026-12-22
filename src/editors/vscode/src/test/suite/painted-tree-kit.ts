/**
 * What VS Code actually PAINTS for a tree row, read from the workbench page over
 * the remote debugging port `.vscode-test.mjs` opens. A provider's nodes say what
 * a row should look like; only the page says what the user sees (GitHub #743).
 * Implements [SE-LOADING-FEEDBACK] test support.
 */
import * as assert from 'node:assert/strict';
import { isRecord } from '../../utils.js';

/** One painted tree row. */
export interface PaintedRow {
  readonly label: string;
  readonly description: string;
  /** The codicon ids on the row's icon, such as `project` or `loading`. */
  readonly icon: string;
  /** Whether the icon is animated. */
  readonly spinning: boolean;
}

/** A connection to the workbench page. */
export interface WorkbenchPage {
  /** Every painted row of every custom tree view, top to bottom. */
  readonly rows: () => Promise<readonly PaintedRow[]>;
  readonly close: () => void;
}

/** Runs in the page, so it may use only what the page has. */
const READ_ROWS = `[...document.querySelectorAll('.custom-view-tree-node-item')].map((row) => {
  const text = (selector) => row.querySelector(selector)?.textContent ?? '';
  const classes = [...(row.querySelector('.custom-view-tree-node-item-icon')?.classList ?? [])];
  const icon = classes.find((name) => name.startsWith('codicon-') && !name.startsWith('codicon-modifier-'));
  return {
    label: text('.label-name'),
    description: text('.label-description'),
    icon: icon?.slice('codicon-'.length) ?? '',
    spinning: classes.includes('codicon-modifier-spin'),
  };
})`;

/** Connect to the page showing the workbench of this test host. */
export async function connectWorkbench(): Promise<WorkbenchPage> {
  const port = process.env['SHARPLSP_WORKBENCH_PORT'];
  assert.ok(port, '.vscode-test.mjs names the port the workbench is debugged on');
  const response = await fetch(`http://127.0.0.1:${port}/json/list`);
  const targets = (await response.json()) as {
    readonly type: string;
    readonly url: string;
    readonly webSocketDebuggerUrl: string;
  }[];
  const page = targets.find(({ type, url }) => type === 'page' && url.includes('workbench'));
  assert.ok(page, `one target is the workbench: ${targets.map(({ url }) => url).join(', ')}`);
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise<void>((resolve, reject) => {
    socket.addEventListener('open', () => {
      resolve();
    });
    socket.addEventListener('error', () => {
      reject(new Error('the workbench page refused the debugging connection'));
    });
  });
  let sent = 0;
  return {
    rows: async () => {
      sent += 1;
      return (await evaluate(socket, sent, READ_ROWS)) as readonly PaintedRow[];
    },
    close: () => {
      socket.close();
    },
  };
}

/** The value of `expression` in the page. */
async function evaluate(socket: WebSocket, id: number, expression: string): Promise<unknown> {
  return new Promise((resolve, reject) => {
    const receive = (event: MessageEvent): void => {
      const reply: unknown = JSON.parse(String(event.data));
      if (!isRecord(reply) || reply.id !== id) return;
      socket.removeEventListener('message', receive);
      const outer = isRecord(reply.result) ? reply.result : {};
      if (outer.exceptionDetails !== undefined || !isRecord(outer.result)) {
        reject(new Error(`the page could not answer: ${JSON.stringify(reply)}`));
        return;
      }
      resolve(outer.result.value);
    };
    socket.addEventListener('message', receive);
    socket.send(
      JSON.stringify({
        id,
        method: 'Runtime.evaluate',
        params: { expression, returnByValue: true },
      }),
    );
  });
}
