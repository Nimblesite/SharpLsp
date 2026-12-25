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
time in path order, and what it did not deliver stays pending
(`failedHandOver`). The host then drops that compiler, and the one that
replaces it is sent every open buffer again (`restore_session`): that recovery
is outside this model, so a failure ends a run here.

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
   deliver is still pending.
7. Opening a workspace sends every buffer it lists (`replay_overlays`). An edit
   that lands while they are on their way reaches the compiler before the next
   answer, because what was owed is settled before the buffers are read;
   settling it afterwards loses the edit.

Tied to the shipped code: `printTables` below is replayed on `SidecarManager`,
and `busy_edit_tests.rs` lands edits in the middle of a replay.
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

variable {Path Text : Type} [DecidableEq Path]

/-- Replace one path's value. -/
def set {Value : Type} (values : Path → Value) (path : Path) (value : Value) : Path → Value :=
  fun other => if other = path then value else values other

/-- `reconcile_editor_updates`: each pending path takes the host's current text. -/
def handOver (state : State Path Text) : State Path Text :=
  { state with
    compiler := fun path => if state.pending path then state.host path else state.compiler path,
    pending := fun _ => false }

/-- `notify_did_change` and `changes::closed`: a busy compiler is owed the
    path. An idle one is handed whatever it was still owed, then told the text
    at once. -/
def edit (state : State Path Text) (path : Path) (text : Text) : State Path Text :=
  if state.busy then
    { state with host := set state.host path text, pending := set state.pending path true }
  else
    { state with
      host := set state.host path text
      compiler := set (handOver state).compiler path text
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

/-- An idle compiler is told at once, and is owed nothing more. -/
theorem idleCompilerIsToldAtOnce (state : State Path Text) (path : Path) (text : Text)
    (idle : state.busy = false) :
    (edit state path text).compiler path = text ∧
      ∀ other, (edit state path text).pending other = false := by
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
/-- A failed hand-over leaves the paths that are not pending in step: what it
    delivered is the host's text. -/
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
      · simpa [step, edit, busy, set, same, handOver] using handOverIsCurrent state inStep path
  | ask => exact handOverIsCurrent state inStep path
  | answered => exact inStep path settled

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

/-! ## Opening a workspace while the user types -/

/-- `replay_overlays`: the paths `listed` by the workspace stop being pending,
    then their buffers are read and sent, owed or not, by a compiler that is
    busy from there on. -/
def replay (state : State Path Text) (listed : Path → Bool) : State Path Text :=
  { state with
    compiler := fun path => if listed path then state.host path else state.compiler path,
    pending := fun path => state.pending path && !listed path,
    busy := true }

omit [DecidableEq Path] in
/-- A replay keeps the paths that are not pending in step: what it settled, it
    sent. -/
theorem replayKeepsInStep (state : State Path Text) (inStep : InStep state)
    (listed : Path → Bool) : InStep (replay state listed) := by
  intro path settled
  cases sent : listed path with
  | true => simp [replay, sent]
  | false =>
    simp [replay, sent] at settled ⊢
    exact inStep path settled

/-- Whatever the user types while a workspace opens, the next request is
    answered from it. -/
theorem editsDuringAReplayReachTheCompiler (state : State Path Text)
    (inStep : InStep state) (listed : Path → Bool) (typed : List (Step Path Text))
    (path : Path) :
    let asked := step (run (replay state listed) typed) .ask
    asked.compiler path = asked.host path :=
  (everyRequestSeesTheLatestText typed _ (replayKeepsInStep state inStep listed) path).1

/-- The order matters: a replay that settles the paths it sent only once they
    have arrived forgets an edit that landed meanwhile, and the next request is
    answered from the text the user replaced. -/
theorem settlingAfterwardsLosesAnEdit :
    let opened : State Nat Nat :=
      { host := fun _ => 0, compiler := fun _ => 0, pending := fun _ => false, busy := false }
    let typed := run (replay opened fun _ => true) [.edit 0 1]
    let asked := step { typed with pending := fun _ => false } .ask
    asked.host 0 = 1 ∧ asked.compiler 0 = 0 := by
  decide

/-! ## The table the shipped hand-over is replayed against

`printTables` prints every script of a request and four more acts on two paths,
closed by a request, and every shorter one a failed hand-over ends, with the
state after each act. `docs/models/editor-hand-over-conformance.json`
holds it (`make _proofs-lean` diffs the two), and a Rust test plays each script
on the shipped `SidecarManager` and checks the compiler's texts, the owed paths
and whether the compiler is busy after every act. -/

/-- What a host can do to a compiler, on numbered paths. -/
inductive Act where
  /-- A buffer changes; its text is the act's own number. -/
  | edit (path : Nat)
  /-- A request starts, and is held. -/
  | ask
  /-- The held request is answered. -/
  | answered
  /-- A request whose hand-over fails: the compiler dies on this pending path. -/
  | died (path : Nat)

/-- The state an act leaves. Paths are handed over in order, so a compiler
    that dies on a path was handed exactly the pending paths before it. -/
def after (state : State Nat Nat) (text : Nat) : Act → State Nat Nat
  | .edit path => step state (.edit path text)
  | .ask => step state .ask
  | .answered => step state .answered
  | .died path => failedHandOver state fun other => decide (other < path)

/-- Every act the host can go on from: one request holds the compiler at a time. -/
def acts (state : State Nat Nat) : List Act :=
  [.edit 0, .edit 1, if state.busy then .answered else .ask]

/-- The deaths that can end a script: an idle compiler dies on a path it is
    handed, which only a pending one is. -/
def deaths (state : State Nat Nat) : List (List Act) :=
  if state.busy then [] else ([0, 1].filter state.pending).map fun path => [.died path]

/-- Both paths hold text 0, on both sides, and the compiler is idle. -/
def start : State Nat Nat :=
  { host := fun _ => 0, compiler := fun _ => 0, pending := fun _ => false, busy := false }

/-- The start is in step, so `runKeepsInStep` and `everyRequestSeesTheLatestText`
    hold for every state the table prints. -/
theorem startInStep : InStep start := fun _ _ => rfl

/-- Every script of `more` acts from `state`, closed by a request, and every
    shorter one a death ends. -/
def scripts : Nat → Nat → State Nat Nat → List (List Act)
  | 0, _, state => deaths state ++ [if state.busy then [.answered, .ask] else [.ask]]
  | more + 1, text, state => deaths state ++ (acts state).flatMap fun act =>
      (scripts more (text + 1) (after state text act)).map (act :: ·)

/-- An act's name, and the path it is about. -/
def Act.named : Act → String
  | .edit path => s!"\"act\": \"edit\", \"path\": {path}"
  | .ask => "\"act\": \"ask\""
  | .answered => "\"act\": \"answered\""
  | .died path => s!"\"act\": \"died\", \"path\": {path}"

/-- Each act of a script with the state it leaves. -/
def observed : Nat → State Nat Nat → List Act → List String
  | _, _, [] => []
  | text, state, act :: rest =>
    let next := after state text act
    (s!"\{{act.named}, \"text\": {text}, \"compiler\": {[0, 1].map next.compiler}, " ++
      s!"\"owed\": {[0, 1].filter next.pending}, \"busy\": {next.busy}}") ::
        observed (text + 1) next rest

/-- The table's scripts: a request takes the compiler, then four acts follow, so
    edits meet a busy compiler, both paths can be owed at once, and a compiler
    can die after it took one of them. -/
def table : List (List Act) :=
  (scripts 4 2 (after start 1 .ask)).map (.ask :: ·)

/-- Print the table (`make _proofs-lean`). -/
def printTables : IO Unit :=
  IO.println ("[\n  " ++ ",\n  ".intercalate (table.map fun script =>
    "[" ++ ", ".intercalate (observed 1 start script) ++ "]") ++ "\n]")

end SharpLsp.EditorHandOver
