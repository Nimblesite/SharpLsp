// Signal-owned lifecycle and reporting state for the native Solution Explorer progress bar.
// Implements [SE-LOADING-FEEDBACK].
import { type Progress, window } from 'vscode';
import { VIEW_SOLUTION_EXPLORER } from './constants.js';
import type { LoadProgressSummary } from './load-progress.js';
import { samePath } from './paths';
import { Signal } from './signals.js';

interface ProgressBar {
  readonly target: string | undefined;
  readonly token: symbol;
  readonly finish: () => void;
  readonly summary: LoadProgressSummary;
  readonly reporter?: Progress<{ message?: string; increment?: number }>;
  readonly percent: number;
  readonly determinate: boolean;
}

const bars = new Signal<ReadonlyMap<symbol, ProgressBar>>(new Map());

export function presentLoadProgress(
  owner: symbol,
  target: string | undefined,
  summary: LoadProgressSummary | undefined,
): void {
  const active = bars.peek().get(owner);
  if (summary === undefined) {
    closeLoadProgress(owner);
  } else if (active !== undefined && sameTarget(active.target, target)) {
    report(owner, { ...active, summary });
  } else {
    closeLoadProgress(owner);
    open(owner, target, summary);
  }
}

export function closeLoadProgress(owner: symbol): void {
  const active = bars.peek().get(owner);
  if (active === undefined) return;
  const next = new Map(bars.peek());
  next.delete(owner);
  bars.value = next;
  active.finish();
}

function sameTarget(previous: string | undefined, current: string | undefined): boolean {
  return (
    previous === current ||
    (previous !== undefined && current !== undefined && samePath(previous, current))
  );
}

function open(owner: symbol, target: string | undefined, summary: LoadProgressSummary): void {
  const token = Symbol();
  // VS Code can attach the native reporter before withProgress returns.
  const done = new Promise<void>((finish) => {
    save(owner, { target, token, finish, summary, percent: 0, determinate: false });
  });
  void window.withProgress({ location: { viewId: VIEW_SOLUTION_EXPLORER } }, async (reporter) => {
    const active = bars.peek().get(owner);
    if (active?.token !== token) return;
    report(owner, { ...active, reporter });
    await done;
  });
}

function report(owner: symbol, bar: ProgressBar): void {
  const { reporter, summary } = bar;
  if (reporter === undefined) {
    save(owner, bar);
    return;
  }
  const percent = Math.max(bar.percent, summary.percent ?? 0);
  const determinate = bar.determinate || summary.percent !== undefined;
  save(owner, { ...bar, percent, determinate });
  // VS Code changes a determinate bar back to infinite when increment is omitted.
  reporter.report({
    message: summary.text,
    ...(determinate ? { increment: percent - bar.percent } : {}),
  });
}

function save(owner: symbol, bar: ProgressBar): void {
  const next = new Map(bars.peek());
  next.set(owner, bar);
  bars.value = next;
}
