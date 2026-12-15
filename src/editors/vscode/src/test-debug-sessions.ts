/**
 * The debug sessions one Debug-profile run attached, keyed by the pid each holds.
 *
 * Aborting the run kills its `dotnet test` tree, and the run ends its sessions
 * with it: netcoredbg does not always notice that a killed debuggee is gone, so
 * a session left to find out could outlive its run with its adapter and router.
 *
 * Implements [DEBUG-FEATURES-TESTS].
 */
import * as vscode from 'vscode';
import type { App } from './app.js';
import { info, warn } from './log';

/** The pid a session was aimed at. */
export function pidOf(session: vscode.DebugSession): number {
  return Number(session.configuration.processId);
}

export class DebugRunSessions {
  private readonly owned = new Set<number>();
  private readonly live = new Map<number, vscode.DebugSession>();
  /** Pids whose session terminate event has already fired. */
  private readonly ended = new Set<number>();
  /** Resolves `whenEnded` promises as their sessions terminate. */
  private readonly waiters = new Map<number, () => void>();

  // Kept the moment it starts: a controller's test host can announce itself
  // before `startDebugging` has even resolved, and an abort can land there too.
  private readonly starts = vscode.debug.onDidStartDebugSession((session) => {
    if (!this.owned.has(pidOf(session))) return;
    this.live.set(pidOf(session), session);
    if (this.stop.aborted) this.endLive();
  });

  private readonly ends = vscode.debug.onDidTerminateDebugSession((session) => {
    const pid = pidOf(session);
    this.live.delete(pid);
    this.ended.add(pid);
    this.waiters.get(pid)?.();
    this.waiters.delete(pid);
  });

  constructor(
    private readonly app: App,
    private readonly stop: AbortSignal,
  ) {
    stop.addEventListener('abort', this.endLive, { once: true });
  }

  /** Claim `pid` before its session can start. */
  public own(pid: number): void {
    this.owned.add(pid);
  }

  public owns(pid: number): boolean {
    return this.owned.has(pid);
  }

  /** The live sessions, as they stand now. */
  public entries(): (readonly [number, vscode.DebugSession])[] {
    return [...this.live];
  }

  /** Whoever called is already ending the session on `pid`. */
  public handOver(pid: number): void {
    this.live.delete(pid);
  }

  /** Settles once the session on `pid` TERMINATED — not a mere request reply — or at once when it already ended or the run is dying. */
  public async whenEnded(pid: number): Promise<void> {
    if (this.ended.has(pid) || this.stop.aborted) return;
    await new Promise<void>((resolve) => {
      const onAbort = (): void => {
        resolve();
      };
      this.stop.addEventListener('abort', onAbort, { once: true });
      this.waiters.set(pid, () => {
        this.stop.removeEventListener('abort', onAbort);
        resolve();
      });
    });
  }

  /** The run settled: nothing waits for a session any longer. */
  public settle(): void {
    this.ends.dispose();
    for (const release of this.waiters.values()) release();
    this.waiters.clear();
  }

  /** No attach is in flight, so no session of this run can start any more. */
  public dispose(): void {
    this.starts.dispose();
    this.stop.removeEventListener('abort', this.endLive);
  }

  private readonly endLive = (): void => {
    const sessions = this.entries();
    this.live.clear();
    for (const [pid, session] of sessions) {
      info(this.app, `Test debug: the run was aborted; ending the session on pid ${String(pid)}`);
      vscode.debug.stopDebugging(session).then(undefined, (cause: unknown) => {
        warn(this.app, `Test debug: ending the session on ${String(pid)} failed: ${String(cause)}`);
      });
    }
  };
}
