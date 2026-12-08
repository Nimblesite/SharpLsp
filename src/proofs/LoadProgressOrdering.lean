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

end SharpLsp.LoadProgressOrdering
