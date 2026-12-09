/-!
The VS Code selection generation guards calls to populate Solution Explorer,
persist the selection, and clear load progress on failure.
Implements [SE-SOLUTION], [SE-LOADING-FEEDBACK], [VSCODE-REACTIVITY-STATE].
-/

namespace SharpLsp.SolutionSelection

set_option warningAsError true

/-- The portions of the editor that an asynchronous selection may write to. -/
structure State (Solution : Type) where
  generation : Nat
  explorer : Option Solution
  remembered : Option Solution
  loading : Bool

inductive Event (Solution : Type) where
  | supersede
  | show (token : Nat) (selected : Solution)
  | remember (token : Nat) (selected : Solution)
  | fail (token : Nat)

/-- Each callback must check its captured generation at the point of its write. -/
def step {Solution : Type} (state : State Solution) : Event Solution → State Solution
  | .supersede => { state with generation := state.generation + 1 }
  | .show token selected =>
      if token = state.generation then { state with explorer := some selected } else state
  | .remember token selected =>
      if token = state.generation then { state with remembered := some selected } else state
  | .fail token =>
      if token = state.generation then { state with loading := false } else state

def run {Solution : Type} (state : State Solution) (events : List (Event Solution)) : State Solution :=
  events.foldl step state

theorem step_preserves_generation_order {Solution : Type} (state : State Solution)
    (event : Event Solution) : state.generation ≤ (step state event).generation := by
  cases event <;> simp [step] <;> split <;> simp

theorem run_preserves_generation_order {Solution : Type} (state : State Solution)
    (events : List (Event Solution)) : state.generation ≤ (run state events).generation := by
  induction events generalizing state with
  | nil => exact Nat.le_refl _
  | cons event rest inductionHypothesis =>
      exact Nat.le_trans (step_preserves_generation_order state event)
        (inductionHypothesis (step state event))

/-- Once superseded, neither success nor failure can change the current editor,
    even after any further sequence of selection activity. -/
theorem superseded_callbacks_leave_state_unchanged {Solution : Type}
    (state : State Solution) (events : List (Event Solution)) (old : Solution) (token : Nat)
    (expired : token < state.generation) :
    let current := run state events
    step current (.show token old) = current ∧
    step current (.remember token old) = current ∧
    step current (.fail token) = current := by
  have stale := Nat.ne_of_lt (Nat.lt_of_lt_of_le expired (run_preserves_generation_order state events))
  simp [step, stale]

/-- Current success can publish and remember the choice, and current failure
    can end its loading feedback. -/
theorem current_callbacks_can_write {Solution : Type} (state : State Solution) (selected : Solution) :
    (step state (.show state.generation selected)).explorer = some selected ∧
    (step state (.remember state.generation selected)).remembered = some selected ∧
    (step state (.fail state.generation)).loading = false := by
  simp [step]

/-- A configuration reply may start a pick only while its captured selection is current. -/
def startConfigured {Solution : Type} (state : State Solution) (token : Nat) : State Solution :=
  if token = state.generation then
    { state with generation := state.generation + 1, loading := true }
  else state

theorem supersededConfigurationCannotStartAnotherPick {Solution : Type} (state : State Solution)
    (events : List (Event Solution)) (token : Nat) (expired : token < state.generation) :
    startConfigured (run state events) token = run state events := by
  have stale := Nat.ne_of_lt (Nat.lt_of_lt_of_le expired (run_preserves_generation_order state events))
  simp [startConfigured, stale]

end SharpLsp.SolutionSelection

namespace SharpLsp.ProjectRequestIdentity

set_option warningAsError true

/- A fresh token models the unique symbol allocated by each project request.
   Removing the project discards its current token without reusing it. -/
structure Request where
  next : Nat
  current : Option Nat

def issue (request : Request) : Request :=
  { next := request.next.succ, current := some request.next }

def forget (request : Request) : Request :=
  { request with current := none }

def accepts (request : Request) (reply : Nat) : Prop :=
  request.current = some reply

theorem removalRejectsEveryOldReply (request : Request) (reply : Nat) :
    ¬ accepts (forget request) reply := by
  simp [accepts, forget]

theorem readdingTheSameProjectRejectsTheFirstReply (request : Request) :
    ¬ accepts (issue (forget (issue request))) request.next := by
  simp [accepts, forget, issue]

end SharpLsp.ProjectRequestIdentity

namespace SharpLsp.WorkspaceHold

set_option warningAsError true

/-- The workspace a compiler currently holds, matching `OpenedWorkspace` in `workspace_open.rs`. -/
structure Held (Target : Type) where
  target : Target
  generation : Nat
  autoRestore : Bool
  inputsDigest : Nat

def maySkipReopen {Target : Type} (held : Held Target) (target : Target)
    (generation : Nat) (autoRestore : Bool) (inputsDigest : Nat) : Prop :=
  held.target = target ∧
  held.generation = generation ∧
  held.autoRestore = autoRestore ∧
  held.inputsDigest = inputsDigest

theorem sameSelectionUnchangedSkipsReopen {Target : Type} (held : Held Target) :
    maySkipReopen held held.target held.generation held.autoRestore held.inputsDigest := by
  exact ⟨rfl, rfl, rfl, rfl⟩

theorem returnVisitAfterSwitchNeverSkipsReopen {Target : Type} (held : Held Target)
    (newGeneration : Nat) (switched : held.generation < newGeneration)
    (autoRestore : Bool) (digest : Nat) :
    ¬ maySkipReopen held held.target newGeneration autoRestore digest := by
  intro h
  exact Nat.ne_of_lt switched h.2.1

theorem restorePolicyToggleNeverSkipsReopen {Target : Type} (held : Held Target)
    (digest : Nat) :
    ¬ maySkipReopen held held.target held.generation (!held.autoRestore) digest := by
  intro h
  cases hr : held.autoRestore <;> simp [maySkipReopen, hr] at h

theorem changedInputDigestNeverSkipsReopen {Target : Type} (held : Held Target)
    (newDigest : Nat) (changed : held.inputsDigest ≠ newDigest) :
    ¬ maySkipReopen held held.target held.generation held.autoRestore newDigest := by
  intro h
  exact changed h.2.2.2

end SharpLsp.WorkspaceHold
