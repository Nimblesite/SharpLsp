// A request to stop, held until the workbench has shown the stop it follows.
//
// On a `stopped` event VS Code opens the top frame's editor and only THEN moves
// its debug focus to that frame, without asking whether the session is still
// alive. A session stopped while that editor was opening ended first and was
// focused after: the dead session kept the debug toolbar, Continue answered "No
// debugger available", and because VS Code only follows a stop of the session it
// has focused, no later session in the window could take the toolbar back.
//
// The workbench cannot be told to let go, so the session is kept alive until the
// focus has landed. That takes milliseconds, and nothing waits when no stop is
// pending.
//
// Implements [DEBUG-ARCHITECTURE-ROUTER] "Adapter lifecycle".
import * as vscode from 'vscode';
import { isRecord, type DapMessage } from './dap-emulate';
import { asksToStop } from './dap-shutdown';

/**
 * The longest a stop request waits for the focus. Below the two seconds VS Code
 * gives a `disconnect` before it drops the adapter, with time left to detach.
 */
export const FOCUS_DEADLINE_MS = 1_000;

/** Client requests after which the last stop is no longer the one on show. */
const RESUMING: readonly string[] = ['continue', 'next', 'stepIn', 'stepOut', 'goto', 'restart'];

/** Events after which no frame of the last stop will be focused. */
const UNSTOPPING: readonly string[] = ['continued', 'exited', 'terminated'];

/** What the workbench says about its debug focus, for ONE session. */
export interface WorkbenchFocus {
  /** True while a frame of another session holds the focus, which VS Code then leaves there. */
  heldElsewhere(): boolean;
  /** Call `landed` each time a frame of this session takes the focus. */
  onLanded(landed: () => void): vscode.Disposable;
}

/** The focus VS Code reports for `session`. */
export function workbenchFocus(session: vscode.DebugSession): WorkbenchFocus {
  const frameSession = (): string | undefined => {
    const item = vscode.debug.activeStackItem;
    return item instanceof vscode.DebugStackFrame ? item.session.id : undefined;
  };
  return {
    heldElsewhere: () => ![undefined, session.id].includes(frameSession()),
    onLanded: (landed) =>
      vscode.debug.onDidChangeActiveStackItem(() => {
        if (frameSession() === session.id) landed();
      }),
  };
}

/** True for the answer that leaves VS Code no frame to focus. */
function walkedNothing(message: DapMessage): boolean {
  if (message.type !== 'response' || message.command !== 'stackTrace') return false;
  const frames = isRecord(message.body) ? message.body.stackFrames : undefined;
  return message.success !== true || !Array.isArray(frames) || frames.length === 0;
}

/** Holds a stop request, and all that follows it, while a stop is still being shown. */
export class StopFocusGate {
  /** A stop reached VS Code and its frame has not been focused yet. */
  private showing = false;
  /** What the client sent from its stop request on, in order; undefined while nothing waits. */
  private held: DapMessage[] | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private readonly watch: vscode.Disposable | undefined;

  constructor(
    private readonly focus: WorkbenchFocus | undefined,
    private readonly forward: (message: DapMessage) => void,
  ) {
    this.watch = focus?.onLanded(() => {
      this.settle();
    });
  }

  /** True when `message` waits here, to be forwarded once the stop is on show. */
  public holds(message: DapMessage): boolean {
    if (this.held !== undefined) {
      this.held.push(message);
      return true;
    }
    if (RESUMING.includes(String(message.command))) this.showing = false;
    if (!this.showing || !asksToStop(message) || this.focus?.heldElsewhere() !== false) {
      return false;
    }
    this.held = [message];
    this.timer = setTimeout(() => {
      this.settle();
    }, FOCUS_DEADLINE_MS);
    return true;
  }

  /** Follow what VS Code is sent: a stop starts a focus; the events below, and an empty walk, end it. */
  public observe(message: DapMessage): void {
    const event = message.type === 'event' ? String(message.event) : '';
    if (event === 'stopped') this.showing = true;
    else if (UNSTOPPING.includes(event) || walkedNothing(message)) this.settle();
  }

  /** The stop is on show, or never will be: let what waited for it through. */
  private settle(): void {
    this.showing = false;
    const held = this.held ?? [];
    this.forget();
    for (const message of held) this.forward(message);
  }

  private forget(): void {
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
    this.held = undefined;
  }

  public dispose(): void {
    this.forget();
    this.watch?.dispose();
  }
}
