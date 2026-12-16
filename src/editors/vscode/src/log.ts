import * as fs from 'node:fs';
import * as os from 'node:os';
import { joinPath } from './paths';
import { window, type LogOutputChannel } from 'vscode';
import { OUTPUT_CHANNEL_NAME, TRACE_CHANNEL_NAME } from './constants.js';
import { guardChannel } from './channel-guard.js';
import { type Signal } from './signals.js';
import type { App } from './app.js';

const LOG_FILE = joinPath(os.tmpdir(), 'sharplsp-vscode.log');

/** Get or create the file log stream. */
function fileStream(app: App): fs.WriteStream {
  const stream = app.logStream.peek() ?? fs.createWriteStream(LOG_FILE, { flags: 'a' });
  app.logStream.value = stream;
  return stream;
}

/** Write a timestamped line to the log file. */
function fileLog(app: App, level: string, message: string): void {
  const ts = new Date().toISOString();
  const line = `[${ts}] [${level}] ${message}\n`;
  try {
    fileStream(app).write(line);
  } catch {
    /* best-effort */
  }
}

/** Lazily create and return the main output channel. */
export function output(app: App): LogOutputChannel {
  // Guarded so a write racing extension-host teardown is a no-op, not an uncaught
  // throw — vscode-languageclient pipes the server's stderr through this channel.
  return openChannel(app.outputChannel, OUTPUT_CHANNEL_NAME);
}

/** Lazily create and return the LSP trace channel. */
export function trace(app: App): LogOutputChannel {
  return openChannel(app.traceChannel, TRACE_CHANNEL_NAME);
}

function openChannel(slot: Signal<LogOutputChannel | undefined>, name: string): LogOutputChannel {
  const channel = slot.peek() ?? guardChannel(window.createOutputChannel(name, { log: true }));
  slot.value = channel;
  return channel;
}

/** Log a timestamped message to the main output channel + file. */
export function info(app: App, message: string): void {
  const ts = new Date().toISOString();
  output(app).appendLine(`[${ts}] ${message}`);
  fileLog(app, 'INFO', message);
}

/** Log a timestamped message to the trace output channel + file. */
export function traceInfo(app: App, message: string): void {
  const ts = new Date().toISOString();
  trace(app).appendLine(`[${ts}] ${message}`);
  fileLog(app, 'TRACE', message);
}

/** Log a warning message to the main output channel + file. */
export function warn(app: App, message: string): void {
  const ts = new Date().toISOString();
  output(app).appendLine(`[${ts}] WARN: ${message}`);
  fileLog(app, 'WARN', message);
}

/** Log an error message to the main output channel + file. */
export function error(app: App, message: string): void {
  const ts = new Date().toISOString();
  output(app).appendLine(`[${ts}] ERROR: ${message}`);
  fileLog(app, 'ERROR', message);
}

/** Return the path to the log file for diagnostics. */
export function logFilePath(): string {
  return LOG_FILE;
}

/** Dispose both channels and close the file log. */
export function dispose(app: App): void {
  app.outputChannel.peek()?.dispose();
  app.traceChannel.peek()?.dispose();
  app.logStream.peek()?.end();
  app.outputChannel.value = undefined;
  app.traceChannel.value = undefined;
  app.logStream.value = undefined;
}
