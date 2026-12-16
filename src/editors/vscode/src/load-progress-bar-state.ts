// Signal-owned lifecycle and reporting state for the native Solution Explorer progress bar.
// Implements [SE-LOADING-FEEDBACK].
import { type Progress, window } from 'vscode';
import { VIEW_SOLUTION_EXPLORER } from './constants.js';
import type { LoadProgressSummary } from './load-progress.js';
import { samePath } from './paths';
import type { App } from './app.js';

export interface ProgressBar {
  readonly target: string | undefined;
  readonly token: symbol;
  readonly finish: () => void;
  readonly summary: LoadProgressSummary;
  readonly reporter?: Progress<{ message?: string; increment?: number }>;
  readonly percent: number;
  readonly determinate: boolean;
}

export function presentLoadProgress(
  app: App,
  owner: symbol,
  target: string | undefined,
  summary: LoadProgressSummary | undefined,
): void {
  const active = app.loadProgressBars.peek().get(owner);
  if (summary === undefined) {
    closeLoadProgress(app, owner);
  } else if (active !== undefined && sameTarget(active.target, target)) {
    report(app, owner, { ...active, summary });
  } else {
    closeLoadProgress(app, owner);
    open(app, owner, target, summary);
  }
}

export function closeLoadProgress(app: App, owner: symbol): void {
  const active = app.loadProgressBars.peek().get(owner);
  if (active === undefined) return;
  const next = new Map(app.loadProgressBars.peek());
  next.delete(owner);
  app.loadProgressBars.value = next;
  active.finish();
}

function sameTarget(previous: string | undefined, current: string | undefined): boolean {
  return (
    previous === current ||
    (previous !== undefined && current !== undefined && samePath(previous, current))
  );
}

function open(
  app: App,
  owner: symbol,
  target: string | undefined,
  summary: LoadProgressSummary,
): void {
  const token = Symbol();
  // VS Code can attach the native reporter before withProgress returns.
  const done = new Promise<void>((finish) => {
    save(app, owner, { target, token, finish, summary, percent: 0, determinate: false });
  });
  void window.withProgress({ location: { viewId: VIEW_SOLUTION_EXPLORER } }, async (reporter) => {
    const active = app.loadProgressBars.peek().get(owner);
    if (active?.token !== token) return;
    report(app, owner, { ...active, reporter });
    await done;
  });
}

function report(app: App, owner: symbol, bar: ProgressBar): void {
  const { reporter, summary } = bar;
  if (reporter === undefined) {
    save(app, owner, bar);
    return;
  }
  const percent = Math.max(bar.percent, summary.percent ?? 0);
  const determinate = bar.determinate || summary.percent !== undefined;
  save(app, owner, { ...bar, percent, determinate });
  // VS Code changes a determinate bar back to infinite when increment is omitted.
  reporter.report({
    message: summary.text,
    ...(determinate ? { increment: percent - bar.percent } : {}),
  });
}

function save(app: App, owner: symbol, bar: ProgressBar): void {
  const next = new Map(app.loadProgressBars.peek());
  next.set(owner, bar);
  app.loadProgressBars.value = next;
}
