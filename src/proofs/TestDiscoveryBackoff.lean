/-!
Formal verification of Test Explorer `noBuild` failure backoff (#697) and
lazy test-project-only source-location selection (#563).
Implements [TEST-REACTIVITY-BUILD], [TEST-GOTO-SOURCE], and [PERF-PROGRESSIVE-LOAD-PROOFS].

Proves:
  1. `unchanged_stamp_always_skips`: after a failed `noBuild` sweep, any repeat
     with the same output fingerprint is skipped (zero `dotnet` spawns).
  2. `first_change_retries_immediately`: after the first failure, the first
     changed output fingerprint retries immediately without waiting.
  3. `backoff_delay_bounded_and_positive`: every consecutive failure `n ≥ 2`
     waits at least `5000` ms and at most `60000` ms.
  4. `within_backoff_always_skips`: rapid failing churn before `nextRetryAt` is
     always skipped even when the output fingerprint changes.
  5. `recovery_and_clear_allow_immediate_run`: a successful listing or manual
     `discover(false)` clears failure state so the next `noBuild` runs immediately.
  6. `selected_test_projects_never_fetch_non_test_libraries`: lazy source-location
     selection only fetches projects matched to discovered test assemblies.
-/

namespace SharpLsp.TestDiscoveryBackoff

set_option warningAsError true

def backoffBaseMs : Nat := 5000
def backoffFactor : Nat := 3
def backoffMaxMs : Nat := 60000

/-- Exact model of `backoffDelayMs` in `src/editors/vscode/src/test-state.ts`. -/
def backoffDelayMs (consecutiveFailures : Nat) : Nat :=
  if consecutiveFailures ≤ 1 then 0
  else Nat.min backoffMaxMs (backoffBaseMs * backoffFactor ^ (consecutiveFailures - 2))

/-- Per-target backoff record matching `FailedDiscoveryState`. -/
structure FailureRecord (Stamp : Type) where
  outputStamp : Stamp
  consecutiveFailures : Nat
  nextRetryAtMs : Nat
  deriving Repr, DecidableEq

/-- Exact model of `shouldSkipFailedNoBuild`. -/
def shouldSkip {Stamp : Type} [DecidableEq Stamp]
    (record : Option (FailureRecord Stamp)) (stamp : Stamp) (nowMs : Nat) : Bool :=
  match record with
  | none => false
  | some entry => decide (entry.outputStamp = stamp ∨ nowMs < entry.nextRetryAtMs)

/-- Exact model of `recordNoBuildOutcome`. -/
def recordOutcome {Stamp : Type}
    (record : Option (FailureRecord Stamp)) (succeeded : Bool) (stamp : Stamp) (nowMs : Nat) :
    Option (FailureRecord Stamp) :=
  if succeeded then
    none
  else
    let failures := (record.map FailureRecord.consecutiveFailures).getD 0 + 1
    let delay := backoffDelayMs failures
    some {
      outputStamp := stamp
      consecutiveFailures := failures
      nextRetryAtMs := if delay = 0 then 0 else nowMs + delay
    }

/-- Exact model of `clearFailedBuildDiscovery` (e.g. manual `discover(false)` or switch). -/
def clearRecord {Stamp : Type} (_record : Option (FailureRecord Stamp)) :
    Option (FailureRecord Stamp) :=
  none

/-- Theorem 1: Unchanged outputs after any failed `noBuild` sweep are always skipped. -/
theorem unchanged_stamp_always_skips {Stamp : Type} [DecidableEq Stamp]
    (prev : Option (FailureRecord Stamp)) (stamp : Stamp) (t1 t2 : Nat) :
    shouldSkip (recordOutcome prev false stamp t1) stamp t2 = true := by
  simp [recordOutcome, shouldSkip]

/-- Theorem 2: After a single initial failure, the first output change retries immediately. -/
theorem first_change_retries_immediately {Stamp : Type} [DecidableEq Stamp]
    (stamp1 stamp2 : Stamp) (hDiff : stamp1 ≠ stamp2) (t1 t2 : Nat) :
    shouldSkip (recordOutcome none false stamp1 t1) stamp2 t2 = false := by
  simp [recordOutcome, backoffDelayMs, shouldSkip, hDiff]

/-- Theorem 3: For `n ≥ 2` consecutive failures, backoff is strictly positive (≥ 5 s) and capped at 60 s. -/
theorem backoff_delay_bounded_and_positive (n : Nat) (hn : 2 ≤ n) :
    backoffBaseMs ≤ backoffDelayMs n ∧ backoffDelayMs n ≤ backoffMaxMs := by
  have hNotLe : ¬ (n ≤ 1) := by omega
  have hPowPos : 1 ≤ backoffFactor ^ (n - 2) := Nat.one_le_pow (n - 2) backoffFactor (by decide)
  have hProdGe : backoffBaseMs ≤ backoffBaseMs * backoffFactor ^ (n - 2) := by
    simpa using Nat.mul_le_mul_left backoffBaseMs hPowPos
  have hCap : backoffBaseMs ≤ backoffMaxMs := by decide
  simp only [backoffDelayMs, hNotLe, ↓reduceIte]
  exact ⟨Nat.le_min.mpr ⟨hCap, hProdGe⟩, Nat.min_le_left _ _⟩

/-- Theorem 4: On a second consecutive failure, rapid churn within the backoff window is skipped
    even when the output fingerprint changes. -/
theorem within_backoff_always_skips {Stamp : Type} [DecidableEq Stamp]
    (stamp1 stamp2 stamp3 : Stamp) (t1 t2 t3 : Nat)
    (hWithin : t3 < t2 + backoffBaseMs) :
    let afterFirst := recordOutcome none false stamp1 t1
    let afterSecond := recordOutcome afterFirst false stamp2 t2
    shouldSkip afterSecond stamp3 t3 = true := by
  simp [recordOutcome, backoffDelayMs, backoffBaseMs, backoffFactor, backoffMaxMs, shouldSkip]
  exact Or.inr hWithin

/-- Theorem 5: Recovery (success) or manual clear (`discover(false)`) allows immediate retry. -/
theorem recovery_and_clear_allow_immediate_run {Stamp : Type} [DecidableEq Stamp]
    (prev : Option (FailureRecord Stamp)) (stamp1 stamp2 : Stamp) (t1 t2 : Nat) :
    shouldSkip (recordOutcome prev true stamp1 t1) stamp2 t2 = false ∧
    shouldSkip (clearRecord prev) stamp2 t2 = false := by
  simp [recordOutcome, clearRecord, shouldSkip]

/-- Theorem 6: Lazy test-project selection (`selectTestProjects`) never selects a non-test library
    when filtering all solution projects against the test-project predicate. -/
def selectTestProjects {Proj : Type} (isTest : Proj → Bool) (all : List Proj) : List Proj :=
  all.filter isTest

theorem selected_test_projects_never_fetch_non_test_libraries {Proj : Type}
    (isTest : Proj → Bool) (all : List Proj) (p : Proj)
    (hMem : p ∈ selectTestProjects isTest all) :
    isTest p = true := by
  exact (List.mem_filter.mp hMem).2

/-- Exact state-machine model of `DebouncedTrigger` in `src/editors/vscode/src/test-queue.ts` (#693). -/
structure DebounceState where
  timerArmed : Bool
  waitersPending : Bool
  runsFired : Nat
  deriving DecidableEq, Repr

/-- `schedule`: arms (or replaces) the single timer and opens the settle gate. -/
def debounceSchedule (s : DebounceState) : DebounceState :=
  { s with timerArmed := true, waitersPending := true }

/-- `k` consecutive `schedule` calls in a burst before the timer fires. -/
def debounceScheduleN : Nat → DebounceState → DebounceState
  | 0, s => s
  | k + 1, s => debounceSchedule (debounceScheduleN k s)

/-- `cancel` (also called at the start of `discover()` and teardown): disarms the timer
    and settles waiters without firing a sweep. -/
def debounceCancel (s : DebounceState) : DebounceState :=
  { s with timerArmed := false, waitersPending := false }

/-- Timer expiry: fires exactly once if armed, then settles waiters. -/
def debounceFire (s : DebounceState) : DebounceState :=
  if s.timerArmed then
    { timerArmed := false, waitersPending := false, runsFired := s.runsFired + 1 }
  else
    s

/-- Theorem 7: A non-empty burst of `k + 1` schedules coalesces into exactly one run on fire. -/
theorem debounce_burst_fires_once (k : Nat) (s : DebounceState) :
    let after := debounceFire (debounceScheduleN (k + 1) s)
    after.runsFired = s.runsFired + 1 ∧ after.timerArmed = false ∧ after.waitersPending = false := by
  have hRuns : ∀ n, (debounceScheduleN n s).runsFired = s.runsFired := by
    intro n
    induction n with
    | zero => rfl
    | succ m ih => simpa [debounceScheduleN, debounceSchedule] using ih
  simp [debounceFire, debounceScheduleN, debounceSchedule, hRuns]

/-- Theorem 8: `cancel` (teardown or explicit `discover()`) settles waiters immediately and
    prevents any later timer expiry from firing a phantom sweep. -/
theorem debounce_cancel_prevents_phantom_sweep (s : DebounceState) :
    let cancelled := debounceCancel s
    cancelled.timerArmed = false ∧
    cancelled.waitersPending = false ∧
    (debounceFire cancelled).runsFired = s.runsFired := by
  simp [debounceCancel, debounceFire]

end SharpLsp.TestDiscoveryBackoff
