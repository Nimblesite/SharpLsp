/** Reactive signals: the only holder of mutable extension state ([SHARPLSP-ARCHITECTURE-STATE]). */
import { Signal as CoreSignal } from '@preact/signals-core';

export { effect, untracked } from '@preact/signals-core';

/**
 * A value whose readers re-run when it changes.
 *
 * Adds two things to the core signal: `subscribe` reports changes only, never
 * the value already held, and `notify` announces a mutation made in place.
 */
export class Signal<T> extends CoreSignal<T> {
  private readonly mutations = new CoreSignal(0);

  public override get value(): T {
    this.trackMutations();
    return super.value;
  }

  public override set value(next: T) {
    super.value = next;
  }

  /** Call `listener` with each later value. Returns a dispose function. */
  public override subscribe(listener: (value: T) => void): () => void {
    let reports = false;
    const stop = super.subscribe((value) => {
      if (reports) listener(value);
    });
    reports = true;
    return stop;
  }

  private trackMutations(): number {
    return this.mutations.value;
  }

  /** Re-run every reader although the held object is the same one. */
  public notify(): void {
    this.mutations.value = this.mutations.peek() + 1;
  }
}
