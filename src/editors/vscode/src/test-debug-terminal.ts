// The terminal one Debug-profile run shows its output in.
//
// Implements [DEBUG-FEATURES-TESTS].
import * as vscode from 'vscode';
import type { App } from './app.js';
import { info } from './log';

/**
 * A read-only pseudoterminal mirroring the debug run's output.
 *
 * VS Code only delivers pseudoterminal writes after `open`, so early output is
 * buffered. The USER closing the terminal cancels the run; the run ending
 * closes the terminal.
 */
export class DebugRunTerminal implements vscode.Pseudoterminal {
  private readonly writeEmitter = new vscode.EventEmitter<string>();
  private readonly closeEmitter = new vscode.EventEmitter<void>();
  public readonly onDidWrite = this.writeEmitter.event;
  public readonly onDidClose = this.closeEmitter.event;
  private buffered = '';
  private opened = false;
  private ended = false;

  constructor(
    private readonly app: App,
    private readonly onUserClose: () => void,
  ) {}

  public open(): void {
    this.opened = true;
    if (this.buffered.length > 0) {
      this.writeEmitter.fire(this.buffered);
      this.buffered = '';
    }
    // A run that ended before VS Code opened the terminal fired its close into
    // the void: VS Code only listens once it has opened the pty. Close now, or
    // the terminal outlives its run as a ghost beside the next one.
    if (this.ended) this.closeEmitter.fire();
  }

  /** VS Code's notice that the USER disposed the terminal. */
  public close(): void {
    if (this.ended) return;
    // Closing the terminal is a STOP gesture: it aborts the `dotnet test` tree
    // and with it the host being debugged. Said out loud, because the symptom
    // otherwise is a debug session that dies seconds after it attached with
    // nothing anywhere explaining why.
    info(this.app, 'Test debug: the run terminal was closed; aborting the run');
    this.onUserClose();
  }

  /** Mirror one output chunk, normalised to the CRLF terminals require. */
  public write(chunk: string): void {
    const text = chunk.replaceAll('\r\n', '\n').replaceAll('\n', '\r\n');
    if (!this.opened) {
      this.buffered += text;
      return;
    }
    this.writeEmitter.fire(text);
  }

  /** The run is over; close the terminal window. */
  public end(): void {
    if (this.ended) return;
    this.ended = true;
    if (this.opened) this.closeEmitter.fire();
  }
}
