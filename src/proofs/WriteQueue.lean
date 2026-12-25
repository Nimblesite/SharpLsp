/-!
Formal model of the queue that project-file writes and framework switches take
when they leave the input loop ([SHARPLSP-ARCHITECTURE-ROUTING], GitHub #237).

The input loop numbers each write as it arrives: `nuget::lanes::queue_write`
swaps the tail of the queue on the loop, so write `n + 1` holds the end of
write `n`. A write starts on its own task only once the write before it has
ended (`WriteTurn::wait`), and ends when it drops its hold
(`dispatch::off_loop::take`).

Proves:
1. A write starts only after every write that arrived before it has ended, so
   the compiler sees the writes in arrival order.
2. At most one write runs at a time.
3. The queue never stalls: while a write that arrived has not ended, one can
   start or end.
4. Arriving is always possible: the input loop never waits for the queue.
-/

namespace SharpLsp.WriteQueue

set_option warningAsError true

/-- How many writes arrived, and which of them started and ended. -/
structure State where
  /-- Writes are numbered in arrival order: `0`, `1`, ... below this. -/
  arrived : Nat
  /-- Whether write `n` has started on its task. -/
  started : Nat → Bool
  /-- Whether write `n` has ended and dropped its hold. -/
  ended : Nat → Bool

/-- Nothing has arrived. -/
def idle : State := { arrived := 0, started := fun _ => false, ended := fun _ => false }

/-- Set one write's flag. -/
def mark (flags : Nat → Bool) (write : Nat) : Nat → Bool :=
  fun other => if other = write then true else flags other

/-- What the loop and the write tasks do. -/
inductive Step where
  /-- `queue_write`: the loop takes the next place in the queue. -/
  | arrive
  /-- `WriteTurn::wait` returned: write `n` starts. -/
  | start (write : Nat)
  /-- Write `n` answered and dropped its hold. -/
  | finish (write : Nat)

/-- Whether write `n` may start: it arrived, has not started, and the write
    queued before it, if any, has ended. -/
def MayStart (state : State) (write : Nat) : Prop :=
  write < state.arrived ∧ state.started write = false ∧
    (write = 0 ∨ state.ended (write - 1) = true)

/-- Whether write `n` may end: it runs. -/
def MayFinish (state : State) (write : Nat) : Prop :=
  state.started write = true ∧ state.ended write = false

/-- Whether a step may be taken. Arriving is always possible. -/
def Enabled (state : State) : Step → Prop
  | .arrive => True
  | .start write => MayStart state write
  | .finish write => MayFinish state write

/-- One step. -/
def step (state : State) : Step → State
  | .arrive => { state with arrived := state.arrived + 1 }
  | .start write => { state with started := mark state.started write }
  | .finish write => { state with ended := mark state.ended write }

/-- States reached from `idle` by enabled steps. -/
inductive Reachable : State → Prop where
  | idle : Reachable idle
  | step (state : State) (next : Step) :
      Reachable state → Enabled state next → Reachable (step state next)

/-- What every reachable state keeps: only arrived writes start, only started
    writes end, and a write that started has the one before it ended. -/
structure Ordered (state : State) : Prop where
  /-- A write that started had arrived. -/
  startedArrived : ∀ write, state.started write = true → write < state.arrived
  /-- A write that ended had started. -/
  endedStarted : ∀ write, state.ended write = true → state.started write = true
  /-- A write that started has its predecessor ended. -/
  startedAfter : ∀ write, state.started (write + 1) = true → state.ended write = true

/-- The idle queue is ordered. -/
theorem idleOrdered : Ordered idle :=
  ⟨fun _ started => by simp [idle] at started,
   fun _ ended => by simp [idle] at ended,
   fun _ started => by simp [idle] at started⟩

/-- Every enabled step keeps the queue ordered. -/
theorem stepOrdered (state : State) (ordered : Ordered state) (next : Step)
    (enabled : Enabled state next) : Ordered (step state next) := by
  cases next with
  | arrive =>
    exact ⟨fun write started => Nat.lt_succ_of_lt (ordered.startedArrived write started),
      ordered.endedStarted, ordered.startedAfter⟩
  | start write =>
    obtain ⟨arrived, _, before⟩ := enabled
    refine ⟨?_, ?_, ?_⟩
    · intro other started
      by_cases same : other = write
      · simpa [same, step] using arrived
      · simp [step, mark, same] at started
        exact ordered.startedArrived other started
    · intro other ended
      by_cases same : other = write
      · simp [step, mark, same]
      · simp [step, mark, same]
        exact ordered.endedStarted other ended
    · intro other started
      by_cases same : other + 1 = write
      · cases before with
        | inl first => omega
        | inr ended =>
          have : write - 1 = other := by omega
          simpa [step, this] using ended
      · simp [step, mark, same] at started
        exact ordered.startedAfter other started
  | finish write =>
    obtain ⟨running, _⟩ := enabled
    refine ⟨ordered.startedArrived, ?_, ?_⟩
    · intro other ended
      by_cases same : other = write
      · simpa [same, step] using running
      · simp [step, mark, same] at ended
        exact ordered.endedStarted other ended
    · intro other started
      by_cases same : other = write
      · simp [step, mark, same]
      · simp [step, mark, same]
        exact ordered.startedAfter other started

/-- Every reachable state is ordered. -/
theorem reachableOrdered (state : State) (reachable : Reachable state) : Ordered state := by
  induction reachable with
  | idle => exact idleOrdered
  | step state next _ enabled ordered => exact stepOrdered state ordered next enabled

/-- In an ordered queue a write that started has every earlier write ended. -/
theorem earlierEnded (state : State) (ordered : Ordered state) (later : Nat) :
    state.started later = true → ∀ earlier, earlier < later → state.ended earlier = true := by
  induction later with
  | zero => intro _ earlier before; omega
  | succ previous ih =>
    intro started earlier before
    have ended := ordered.startedAfter previous started
    by_cases last : earlier = previous
    · simpa [last] using ended
    · exact ih (ordered.endedStarted previous ended) earlier (by omega)

/-- Arrival order: a write starts only after every write that arrived before
    it has ended. -/
theorem writesRunInArrivalOrder (state : State) (reachable : Reachable state)
    (earlier later : Nat) (before : earlier < later) (started : state.started later = true) :
    state.ended earlier = true :=
  earlierEnded state (reachableOrdered state reachable) later started earlier before

/-- Whether write `n` runs: started and not ended. -/
def Running (state : State) (write : Nat) : Prop :=
  state.started write = true ∧ state.ended write = false

/-- At most one write runs at a time. -/
theorem oneWriteAtATime (state : State) (reachable : Reachable state) (first second : Nat)
    (one : Running state first) (other : Running state second) : first = second := by
  have ordered := reachableOrdered state reachable
  rcases Nat.lt_trichotomy first second with before | same | after
  · have ended := earlierEnded state ordered second other.1 first before
    simp [one.2] at ended
  · exact same
  · have ended := earlierEnded state ordered first one.1 second after
    simp [other.2] at ended

/-- The queue never stalls: while a write that arrived has not ended, some
    write may start or end. -/
theorem neverStalls (state : State) (write : Nat) :
    write < state.arrived → state.ended write = false →
      ∃ ready, MayStart state ready ∨ MayFinish state ready := by
  induction write with
  | zero =>
    intro arrived unfinished
    cases began : state.started 0 with
    | true => exact ⟨0, Or.inr ⟨began, unfinished⟩⟩
    | false => exact ⟨0, Or.inl ⟨arrived, began, Or.inl rfl⟩⟩
  | succ previous ih =>
    intro arrived unfinished
    cases before : state.ended previous with
    | false => exact ih (by omega) before
    | true =>
      cases began : state.started (previous + 1) with
      | true => exact ⟨previous + 1, Or.inr ⟨began, unfinished⟩⟩
      | false => exact ⟨previous + 1, Or.inl ⟨arrived, began, Or.inr (by simpa using before)⟩⟩

/-- The input loop never waits for the queue: a write can always arrive, and
    arriving starts and ends nothing. -/
theorem arrivingNeverWaits (state : State) :
    Enabled state .arrive ∧ (step state .arrive).started = state.started ∧
      (step state .arrive).ended = state.ended :=
  ⟨trivial, rfl, rfl⟩

/-! ## The table the shipped queue is replayed against

`printTables` prints every state of up to three writes with the writes that may
start and end there. `docs/models/write-queue-conformance.json` holds it
(`make _proofs-lean` diffs the two), and a Rust test brings the shipped queue
(`nuget::lanes::queue_write`, `WriteTurn::wait`) to each state and checks that
exactly those writes start, and that the rest then run in arrival order. -/

/-- Whether a step may be taken, decided: what the table prints. -/
def allowed (state : State) : Step → Bool
  | .arrive => true
  | .start write =>
    decide (write < state.arrived) && !state.started write &&
      (decide (write = 0) || state.ended (write - 1))
  | .finish write => state.started write && !state.ended write

/-- `allowed` decides exactly `Enabled`, the relation the theorems are about. -/
theorem allowedIffEnabled (state : State) (next : Step) :
    allowed state next = true ↔ Enabled state next := by
  cases next with
  | arrive => simp [allowed, Enabled]
  | start write => simp [allowed, Enabled, MayStart, and_assoc]
  | finish write => simp [allowed, Enabled, MayFinish]

/-- Take a step when the model allows it. -/
def take (state : State) (next : Step) : Option State :=
  if allowed state next then some (step state next) else none

/-- Take the steps in order from `state`; `none` once the model forbids one. -/
def run (state : State) : List Step → Option State
  | [] => some state
  | next :: rest => (take state next).bind fun after => run after rest

/-- A state `run` ends in is reachable, so every theorem above holds there. -/
theorem runReachable (steps : List Step) : ∀ (state final : State),
    Reachable state → run state steps = some final → Reachable final := by
  induction steps with
  | nil =>
    intro state final reachable ran
    simp only [run, Option.some.injEq] at ran
    exact ran ▸ reachable
  | cons next rest ih =>
    intro state final reachable ran
    by_cases may : allowed state next = true
    · simp only [run, take, may, if_true, Option.bind_some] at ran
      exact ih (step state next) final
        (Reachable.step state next reachable ((allowedIffEnabled state next).mp may)) ran
    · simp [run, take, may] at ran

/-- The steps to the state where `arrived` writes arrived, the first `started`
    started and the first `ended` ended. -/
def path (arrived started ended : Nat) : List Step :=
  List.replicate arrived .arrive ++
    (List.range started).flatMap fun write =>
      if write < ended then [.start write, .finish write] else [.start write]

/-- The writes below `arrived` that `may`. -/
def those (arrived : Nat) (may : Nat → Bool) : List Nat :=
  (List.range arrived).filter may

/-- One state's row, when the model reaches it. -/
def row (arrived started ended : Nat) : Option String :=
  (run idle (path arrived started ended)).map fun state =>
    s!"\{\"arrived\": {arrived}, \"started\": {started}, \"ended\": {ended}, " ++
    s!"\"mayStart\": {those arrived fun write => allowed state (.start write)}, " ++
    s!"\"mayFinish\": {those arrived fun write => allowed state (.finish write)}}"

/-- Every shape of up to `bound` writes: the started lead the ended by at most one. -/
def shapes (bound : Nat) : List (Nat × Nat × Nat) :=
  (List.range (bound + 1)).flatMap fun arrived =>
    (List.range (arrived + 1)).flatMap fun started =>
      (List.range (started + 1)).filterMap fun ended =>
        if started ≤ ended + 1 then some (arrived, started, ended) else none

/-- Print the table (`make _proofs-lean`). -/
def printTables : IO Unit :=
  IO.println ("[\n  " ++ ",\n  ".intercalate
    ((shapes 3).filterMap fun (arrived, started, ended) => row arrived started ended) ++ "\n]")

end SharpLsp.WriteQueue
