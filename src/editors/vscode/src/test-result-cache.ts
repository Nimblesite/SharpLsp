/**
 * The last known outcome of every discovered test.
 *
 * The status CodeLens ([TEST-STATUS-LENS]) paints from this cache, so it
 * outlives the run that filled it — and therefore has to be pruned when the
 * tree changes. A result must not outlive the test it belongs to: after the
 * loaded solution changes, a stale entry would paint an outcome for a test that
 * was never run here.
 *
 * Implements [TEST-REACTIVITY].
 */

import * as vscode from 'vscode';
import type { CacheWriter, CachedTestResult } from './test-reporting.js';

import { forEachLeafIn } from './test-tree.js';
import type { App } from './app.js';

/**
 * Cached outcomes backed by the centralized `testResults` Signal ([VSCODE-REACTIVITY-STATE]).
 * Writes stage per run and publish atomically on {@link fire} so listeners react once per run.
 */
export class TestResultCache {
  private staged: Map<string, CachedTestResult> | undefined;
  private readonly changed = new vscode.EventEmitter<void>();
  private readonly unsubscribe: () => void;

  /** Fires after any test run completes and results are published. */
  public readonly onChanged = this.changed.event;

  constructor(private readonly app: App) {
    this.unsubscribe = app.testResults.subscribe(() => {
      this.changed.fire();
    });
  }

  /** Look up the last known result for a test id. */
  public get(testId: string): CachedTestResult | undefined {
    return this.staged?.get(testId) ?? this.app.testResults.peek().get(testId);
  }

  /** All cached results keyed by test id. */
  public get all(): ReadonlyMap<string, CachedTestResult> {
    return this.app.testResults.value;
  }

  /** Commit staged results to the centralized Signal so listeners repaint once. */
  public fire(): void {
    const next = new Map(this.app.testResults.peek());
    if (this.staged !== undefined) {
      for (const [id, result] of this.staged) next.set(id, result);
      this.staged = undefined;
    }
    this.app.testResults.value = next;
  }

  /** The writer a real RUN reports through; a debug run passes none. */
  public writer(): CacheWriter {
    return (id, result) => {
      this.set(id, result);
    };
  }

  /** Stage one result until {@link fire} commits the run's batch. */
  public set(testId: string, result: CachedTestResult): void {
    this.staged ??= new Map();
    this.staged.set(testId, result);
  }

  /** Forget every outcome: a newly loaded solution's tests were never run here. */
  public clear(): void {
    this.staged = undefined;
    if (this.app.testResults.peek().size > 0) this.app.testResults.value = new Map();
  }

  /**
   * Drop cached outcomes for tests no longer in the tree. Listeners hear about
   * it only when something was actually dropped.
   */
  public pruneTo(items: readonly vscode.TestItem[]): void {
    const alive = new Set<string>();
    forEachLeafIn(items, (item) => alive.add(item.id));
    const current = this.app.testResults.peek();
    const next = new Map<string, CachedTestResult>();
    let dropped = 0;
    for (const [id, result] of current) {
      if (alive.has(id)) next.set(id, result);
      else dropped += 1;
    }
    if (dropped > 0) this.app.testResults.value = next;
  }

  public dispose(): void {
    this.staged = undefined;
    this.unsubscribe();
    this.changed.dispose();
  }
}
