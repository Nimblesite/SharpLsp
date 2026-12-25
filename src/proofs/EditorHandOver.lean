/-!
Formal model of how an editor buffer reaches a compiler that may be busy
([SHARPLSP-ARCHITECTURE-ROUTING], [PERF-PROGRESSIVE-LOAD], GitHub #237).

The input loop never waits for a compiler. An edit or a close that arrives
while the compiler works on a request, or opens a workspace, only marks its
path as pending (`SidecarManager::defer_editor_update`). Every request hands
the pending paths' current buffers over before it is asked
(`reconcile_editor_updates` in `src/sharplsp/src/sidecar/manager/hand_over.rs`).
Whether the compiler is busy is read and acted on under one acquisition of its
transport (`SidecarManager::editor_update`), so `busy` is one atomic fact here
as it is in the code. A hand-over can fail part way: it takes one path at a
time, and what it did not deliver stays pending (`failedHandOver`).

Proves:
1. An edit never depends on the compiler: it is a total step that leaves the
   compiler's busy state alone.
2. A path that is not pending is in step: the compiler holds the host's text.
3. Every request is answered from the host's current text of every path,
   however many edits arrived while the compiler was busy.
4. Only the latest text of a path is handed over, once: a request leaves
   nothing pending.
5. A busy compiler hears nothing of an edit until the next request.
6. A hand-over that fails part way loses nothing: every path it did not
   deliver is still pending, and the next request that succeeds delivers it.
-/

namespace SharpLsp.EditorHandOver

set_option warningAsError true

/-- The host's buffers, the compiler's copy of them, and what is still owed. -/
structure State (Path Text : Type) where
  /-- The text the host holds for each path: its buffer, or the disk text of a closed file. -/
  host : Path → Text
  /-- The text the compiler was last told for each path. -/
  compiler : Path → Text
  /-- Paths whose text changed while the compiler could not be told. -/
  pending : Path → Bool
  /-- Whether the compiler works on a request or opens a workspace. -/
  busy : Bool

/-- What the input loop and the request lane do. -/
inductive Step (Path Text : Type) where
  /-- `didChange` or `didClose`: the host's text of one path is replaced. -/
  | edit (path : Path) (text : Text)
  /-- A request takes the compiler: the pending buffers are handed over first. -/
  | ask
  /-- The compiler answered. -/
  | answered
  /-- A request whose hand-over failed after delivering only these paths. -/
  | failedAsk (delivered : Path → Bool)

variable {Path Text : Type} [DecidableEq Path]

/-- Replace one path's value. -/
def set {Value : Type} (values : Path → Value) (path : Path) (value : Value) : Path → Value :=
  fun other => if other = path then value else values other

/-- `notify_did_change` and `changes::closed`: an idle compiler is told at
    once, a busy one is owed the path. -/
def edit (state : State Path Text) (path : Path) (text : Text) : State Path Text :=
  if state.busy then
    { state with host := set state.host path text, pending := set state.pending path true }
  else
    { state with host := set state.host path text, compiler := set state.compiler path text }

/-- `reconcile_editor_updates`: each pending path takes the host's current text. -/
def handOver (state : State Path Text) : State Path Text :=
  { state with
    compiler := fun path => if state.pending path then state.host path else state.compiler path,
    pending := fun _ => false }

/-- `reconcile_editor_updates` failing part way: only the delivered pending
    paths take the host's text, and only they stop being pending. -/
def failedHandOver (state : State Path Text) (delivered : Path → Bool) : State Path Text :=
  { state with
    compiler := fun path =>
      if state.pending path && delivered path then state.host path else state.compiler path,
    pending := fun path => state.pending path && !delivered path }

/-- One step of the host. -/
def step (state : State Path Text) : Step Path Text → State Path Text
  | .edit path text => edit state path text
  | .ask => { handOver state with busy := true }
  | .answered => { state with busy := false }
  | .failedAsk delivered => failedHandOver state delivered

/-- Every step in order. -/
def run (state : State Path Text) (steps : List (Step Path Text)) : State Path Text :=
  steps.foldl step state

/-- A path that is not pending is in step with the host. -/
def InStep (state : State Path Text) : Prop :=
  ∀ path, state.pending path = false → state.compiler path = state.host path

/-- An edit is a total function of the state: it never waits, and it never
    changes whether the compiler is busy. -/
theorem editLeavesTheCompilerAlone (state : State Path Text) (path : Path) (text : Text) :
    (edit state path text).busy = state.busy := by
  unfold edit
  split <;> rfl

/-- The host always holds the text it was last given. -/
theorem editIsKept (state : State Path Text) (path : Path) (text : Text) :
    (edit state path text).host path = text := by
  unfold edit
  split <;> simp [set]

/-- A busy compiler hears nothing of an edit. -/
theorem busyCompilerHearsNothing (state : State Path Text) (path : Path) (text : Text)
    (busy : state.busy = true) :
    (edit state path text).compiler = state.compiler ∧
      (edit state path text).pending path = true := by
  simp [edit, busy, set]

/-- An idle compiler is told at once. -/
theorem idleCompilerIsToldAtOnce (state : State Path Text) (path : Path) (text : Text)
    (idle : state.busy = false) :
    (edit state path text).compiler path = text := by
  simp [edit, idle, set]

omit [DecidableEq Path] in
/-- A hand-over leaves the compiler holding the host's text of every path. -/
theorem handOverIsCurrent (state : State Path Text) (inStep : InStep state) (path : Path) :
    (handOver state).compiler path = (handOver state).host path := by
  unfold handOver
  cases owed : state.pending path with
  | true => simp [owed]
  | false => simp [owed, inStep path owed]

omit [DecidableEq Path] in
/-- A hand-over leaves nothing pending: no buffer is handed over twice. -/
theorem handOverOwesNothing (state : State Path Text) (path : Path) :
    (handOver state).pending path = false := rfl

omit [DecidableEq Path] in
/-- A failed hand-over forgets nothing: a pending path it did not deliver is
    still pending. -/
theorem failedHandOverKeepsWhatItDidNotDeliver (state : State Path Text)
    (delivered : Path → Bool) (path : Path) (owed : state.pending path = true)
    (missed : delivered path = false) :
    (failedHandOver state delivered).pending path = true := by
  simp [failedHandOver, owed, missed]

omit [DecidableEq Path] in
/-- A failed hand-over leaves the paths that are not pending in step. -/
theorem failedHandOverKeepsInStep (state : State Path Text) (inStep : InStep state)
    (delivered : Path → Bool) : InStep (failedHandOver state delivered) := by
  intro path settled
  cases owed : state.pending path with
  | false => simp [failedHandOver, owed, inStep path owed]
  | true =>
    cases took : delivered path with
    | true => simp [failedHandOver, owed, took]
    | false => simp [failedHandOver, owed, took] at settled

/-- Every step keeps the paths that are not pending in step. -/
theorem stepKeepsInStep (state : State Path Text) (inStep : InStep state)
    (next : Step Path Text) : InStep (step state next) := by
  intro path settled
  cases next with
  | edit changed text =>
    cases busy : state.busy with
    | true =>
      by_cases same : path = changed
      · simp [step, edit, busy, set, same] at settled
      · simp [step, edit, busy, set, same] at settled ⊢
        exact inStep path settled
    | false =>
      by_cases same : path = changed
      · simp [step, edit, busy, set, same]
      · simp [step, edit, busy, set, same] at settled ⊢
        exact inStep path settled
  | ask => exact handOverIsCurrent state inStep path
  | answered => exact inStep path settled
  | failedAsk delivered => exact failedHandOverKeepsInStep state inStep delivered path settled

/-- The invariant holds after any run that began in step. -/
theorem runKeepsInStep (steps : List (Step Path Text)) (state : State Path Text)
    (inStep : InStep state) : InStep (run state steps) := by
  induction steps generalizing state with
  | nil => exact inStep
  | cons next rest ih => exact ih (step state next) (stepKeepsInStep state inStep next)

/-- Whatever happened before, a request is asked with the compiler holding the
    host's current text of every path, and with nothing still pending. -/
theorem everyRequestSeesTheLatestText (steps : List (Step Path Text))
    (state : State Path Text) (inStep : InStep state) (path : Path) :
    let asked := step (run state steps) .ask
    asked.compiler path = asked.host path ∧ asked.pending path = false :=
  ⟨handOverIsCurrent _ (runKeepsInStep steps state inStep) path, rfl⟩

/-- Edits that arrive while the compiler is busy coalesce: the next request
    hands over the last text only. -/
theorem onlyTheLatestTextIsHandedOver (state : State Path Text) (inStep : InStep state)
    (path : Path) (first last : Text) (busy : state.busy = true) :
    (step (edit (edit state path first) path last) .ask).compiler path = last := by
  have kept : (edit (edit state path first) path last).busy = true := by
    rw [editLeavesTheCompilerAlone, editLeavesTheCompilerAlone, busy]
  have current := everyRequestSeesTheLatestText
    [.edit path first, .edit path last] state inStep path
  simp only [run, List.foldl, step] at current
  simp only [step]
  rw [current.1]
  exact editIsKept _ path last

end SharpLsp.EditorHandOver
