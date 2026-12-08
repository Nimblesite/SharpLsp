/** Centralized reactive store for Hot Reload state ([VSCODE-REACTIVITY-STATE]). */
import type * as vscode from 'vscode';
import { Signal } from './signals.js';

/** Whether a `dotnet watch` hot-reload session is currently active. */
export const hotReloadRunning = new Signal<boolean>(false);

/** The active `dotnet watch` terminal handle, if any. */
export const hotReloadTerminal = new Signal<vscode.Terminal | undefined>(undefined);
