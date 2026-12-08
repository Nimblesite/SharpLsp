/-!
Model of the ordered queue for project steps and terminal events in the compiler
event pump. Implements [PERF-PROGRESSIVE-LOAD].
-/

namespace SharpLsp.LoadProgressOrdering

set_option warningAsError true

/-- The pump's pending messages, and its enqueue and delivery traces. -/
structure Trace (Event : Type) where
  submitted : List Event
  delivered : List Event
  pending : List Event

inductive Action (Event : Type) where
  | enqueue (event : Event)
  | deliver

def step {Event : Type} (trace : Trace Event) : Action Event → Trace Event
  | .enqueue event => { trace with
      submitted := trace.submitted ++ [event], pending := trace.pending ++ [event] }
  | .deliver => match trace.pending with
      | [] => trace
      | event :: tail => { trace with delivered := trace.delivered ++ [event], pending := tail }

/-- A delivered event cannot overtake any event already enqueued before it. -/
def ordered {Event : Type} (trace : Trace Event) : Prop :=
  trace.delivered ++ trace.pending = trace.submitted

theorem stepPreservesOrder {Event : Type} (trace : Trace Event) (action : Action Event)
    (valid : ordered trace) : ordered (step trace action) := by
  cases action with
  | enqueue event =>
      simpa [step, ordered, ← List.append_assoc, valid] using congrArg (· ++ [event]) valid
  | deliver =>
      cases queue : trace.pending with
      | nil => simpa [step, queue] using valid
      | cons head tail =>
          simpa [step, ordered, queue, List.append_assoc] using valid

/-- Even when reader and editor scheduling interleave arbitrarily, delivery is
    a prefix of the enqueue trace. Later terminal events cannot pass prior steps. -/
theorem arbitrarySchedulePreservesOrder {Event : Type} (trace : Trace Event)
    (actions : List (Action Event)) (valid : ordered trace) :
    ordered (actions.foldl step trace) := by
  induction actions generalizing trace with
  | nil => exact valid
  | cons action rest ih => exact ih (step trace action) (stepPreservesOrder trace action valid)

/-- Progress phases matching `load-progress.ts:isLanguageLoadActive` and `load_progress.rs`. -/
inductive LoadPhase where
  | restoring
  | loading
  | projectLoaded
  | projectFailed
  | ready
  | languageFailed
  deriving DecidableEq

/-- Whether one `sharplsp/loadProgress` notification leaves a language actively loading. -/
def phaseActive : LoadPhase → Bool
  | .restoring | .loading | .projectLoaded | .projectFailed => true
  | .ready | .languageFailed => false

/-- Applying a stream of `sharplsp/loadProgress` notifications to one language's `active` flag. -/
def applyPhases (initial : Bool) (phases : List LoadPhase) : Bool :=
  phases.foldl (fun _ phase => phaseActive phase) initial

/-- Every `workspace/open` path (initial, watched reopen, or crash-recovery replay)
    emits zero or more project steps followed by `load_progress::finished` (`ready`
    or `languageFailed`), which settles `active = false`. -/
theorem terminalClosureSettlesActive (initial : Bool) (steps : List LoadPhase) (succeeded : Bool) :
    applyPhases initial (steps ++ [if succeeded then .ready else .languageFailed]) = false := by
  cases succeeded <;> simp [applyPhases, List.foldl_append, phaseActive]

/-- Without a terminal `load_progress::finished` event, any non-empty stream of project
    steps leaves `active = true` (the crash-replay wedge ruled out by `replay_workspace`). -/
theorem unclosedProjectStepLeavesActive (initial : Bool) (prefixSteps : List LoadPhase)
    (step : LoadPhase) (hProject : phaseActive step = true) :
    applyPhases initial (prefixSteps ++ [step]) = true := by
  simp [applyPhases, List.foldl_append, hProject]

/-- Language sidecars tracked by `pendingLoadLanguages` (`state.ts`). -/
inductive SidecarLang where
  | csharp
  | fsharp
  deriving DecidableEq

/-- Monotonic narrowing (`reconcilePendingLoadLanguages`) intersects pending with expected. -/
def reconcilePending (pending expected : SidecarLang → Bool) : SidecarLang → Bool :=
  fun l => pending l && expected l

/-- Terminal `ready`/`failed` removes `lang` from `pendingLoadLanguages`. -/
def settlePending (pending : SidecarLang → Bool) (lang : SidecarLang) : SidecarLang → Bool :=
  fun l => if l = lang then false else pending l

/-- Reconciliation and terminal settlement commute: whether `ready` arrives before or after
    `sharplsp/loadSolution` replies with started `languages`, the resulting pending set matches. -/
theorem reconcileSettleCommute (pending expected : SidecarLang → Bool) (lang : SidecarLang) :
    reconcilePending (settlePending pending lang) expected =
      settlePending (reconcilePending pending expected) lang := by
  funext l
  by_cases h : l = lang <;> simp [reconcilePending, settlePending, h]

/-- A disabled sidecar (`expected l = false`) is never left pending after reconciliation. -/
theorem disabledLanguageClearsOnReconcile (pending expected : SidecarLang → Bool)
    (l : SidecarLang) (hDisabled : expected l = false) :
    reconcilePending pending expected l = false := by
  simp [reconcilePending, hDisabled]

/-- Reconciliation is monotonic: an already-settled language can never be re-opened. -/
theorem reconcileMonotonic (pending expected : SidecarLang → Bool) (l : SidecarLang)
    (hSettled : pending l = false) :
    reconcilePending pending expected l = false := by
  simp [reconcilePending, hSettled]

/-- Settling every started language leaves `pendingLoadLanguages` empty in any arrival order. -/
theorem allExpectedSettledClearsPending (pending expected : SidecarLang → Bool)
    (hExpectedSettled : ∀ l, expected l = true → pending l = false) (l : SidecarLang) :
    reconcilePending pending expected l = false := by
  cases hExp : expected l with
  | false => simp [reconcilePending, hExp]
  | true => simp [reconcilePending, hExpectedSettled l hExp]

/-- Client selection/load identity tracking (`selectionGeneration` vs `activeLoadId`). -/
structure LoadIdentityState where
  selectionGen : Nat
  activeLoadId : Nat

/-- Starting a speculative picker (`pickAndLoad`) advances `selectionGen` only. -/
def startSpeculativePicker (s : LoadIdentityState) : LoadIdentityState :=
  { s with selectionGen := s.selectionGen + 1 }

/-- Starting an actual solution load advances `selectionGen` AND binds `activeLoadId`. -/
def startSolutionLoad (s : LoadIdentityState) : LoadIdentityState :=
  let next := s.selectionGen + 1
  { selectionGen := next, activeLoadId := next }

/-- A tagged `sharplsp/loadProgress` notification is accepted iff its `loadId` matches `activeLoadId`. -/
def acceptsTaggedEvent (s : LoadIdentityState) (eventLoadId : Nat) : Bool :=
  decide (eventLoadId = s.activeLoadId)

/-- Dismissing a speculative picker never drops events for the active solution load. -/
theorem speculativePickerPreservesActiveLoadId (s : LoadIdentityState) :
    acceptsTaggedEvent (startSpeculativePicker s) s.activeLoadId = true := by
  simp [acceptsTaggedEvent, startSpeculativePicker]

/-- Starting a new solution load strictly supersedes any prior active load id (`A → B → A`). -/
theorem newLoadSupersedesPriorLoadId (s : LoadIdentityState) (hInv : s.activeLoadId ≤ s.selectionGen) :
    acceptsTaggedEvent (startSolutionLoad s) s.activeLoadId = false := by
  simp [acceptsTaggedEvent, startSolutionLoad]
  omega

end SharpLsp.LoadProgressOrdering
