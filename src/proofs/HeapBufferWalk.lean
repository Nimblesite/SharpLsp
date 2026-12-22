/-!
Formal verification of heap snapshot buffer growth and EventPipe stream stall
detection (#719). Implements [PROFILER-SHARED-LIBRARY-ENGINE-HEAP] and
[PROF-DOTNET-HEAP-CAPTURE].

Mirrors `HeapBuffer`, `WalkClock`, and `HeapCapture.WorthRepeating` in
`src/sidecars/SharpLsp.Profiler.Engine/HeapBuffer.cs` and `HeapCapture.cs`.

Proves:
  1. `next_strictly_increases_and_bounded`: below the ceiling, `nextBuffer`
     strictly increases any positive buffer and never exceeds `ceiling`.
  2. `next_at_or_above_ceiling_stops`: at or above the ceiling, `nextBuffer`
     returns `none`, guaranteeing termination.
  3. `sub_block_header_never_arms_clock`: raw stream reads whose cumulative
     total stays below `streamBlockBytes` (64 KiB) never arm `WalkClock`.
  4. `block_crossing_arms_and_stalls_after_quiet`: crossing a 64 KiB block
     boundary arms `WalkClock` at `now`, so silence past `quiet` stalls even
     when EventPipe's 10 MB SequencePoint threshold never fired a CLR callback.
  5. `sub_block_trickle_preserves_stall`: small trailing background events that
     stay inside the current 64 KiB block never reset `last`, preserving stall
     liveness.
  6. `kept_snapshot_never_drops_and_is_collected`: whenever `keepGraph` holds,
     `lost = 0` and `collected = true`.
-/

namespace SharpLsp.HeapBufferWalk

set_option warningAsError true

/-- Exact match for `WalkClock.StreamBlockBytes` in `HeapBuffer.cs`. -/
def streamBlockBytes : Nat := 65536

/-- Exact model of `HeapBuffer.Next` in `HeapBuffer.cs`. -/
def nextBuffer (bufferMB ceilingMB : Nat) : Option Nat :=
  if bufferMB ≥ ceilingMB then none
  else some (Nat.min (bufferMB * 2) ceilingMB)

/-- Exact model of `WalkClock` state in `HeapBuffer.cs`. -/
structure WalkClockState where
  lastMs : Nat
  streamBytes : Nat
  deriving Repr, DecidableEq

/-- Initial `WalkClock` state (`_last = 0`, `_streamBytes = 0`). -/
def WalkClockState.empty : WalkClockState := ⟨0, 0⟩

/-- Exact model of `WalkClock.RecordBytes`. -/
def WalkClockState.recordBytes (s : WalkClockState) (count nowMs : Nat) : WalkClockState :=
  if count = 0 then s
  else
    let total := s.streamBytes + count
    let crossed := total / streamBlockBytes > s.streamBytes / streamBlockBytes
    { lastMs := if crossed then nowMs else s.lastMs, streamBytes := total }

/-- Exact model of `WalkClock.Stalled`. -/
def WalkClockState.stalled (s : WalkClockState) (nowMs quietMs : Nat) : Bool :=
  decide (s.lastMs ≠ 0 ∧ nowMs > s.lastMs + quietMs)

/-- Exact model of `SessionEnd` in `GcWatch.cs`. -/
inductive SessionEnd where
  | watched
  | streamEnded
  | deadlinePassed
  | abandoned
  deriving Repr, DecidableEq

/-- Exact model of `HeapCapture.WorthRepeating` in `HeapCapture.cs`. -/
def worthRepeating (ended : SessionEnd) (lost : Nat) (collected : Bool) : Bool :=
  decide (lost > 0) || (decide (ended = SessionEnd.abandoned) && !collected)

/-- Whether `HeapCapture.Attempt` keeps and returns the captured graph. -/
def keepGraph (ended : SessionEnd) (lost : Nat) (collected : Bool) : Bool :=
  !worthRepeating ended lost collected && collected

theorem next_strictly_increases_and_bounded
    (bufferMB ceilingMB : Nat)
    (hPos : 0 < bufferMB)
    (hBelow : bufferMB < ceilingMB) :
    ∃ next, nextBuffer bufferMB ceilingMB = some next ∧ bufferMB < next ∧ next ≤ ceilingMB := by
  refine ⟨Nat.min (bufferMB * 2) ceilingMB, ?_, ?_, Nat.min_le_right _ _⟩
  · unfold nextBuffer
    have hNotGe : ¬ bufferMB ≥ ceilingMB := by omega
    simp [hNotGe]
  · exact Nat.lt_min.mpr ⟨by omega, hBelow⟩

theorem next_at_or_above_ceiling_stops
    (bufferMB ceilingMB : Nat)
    (hGe : bufferMB ≥ ceilingMB) :
    nextBuffer bufferMB ceilingMB = none := by
  unfold nextBuffer
  simp [hGe]

theorem sub_block_header_never_arms_clock
    (s : WalkClockState) (count nowMs quietMs checkMs : Nat)
    (hUnarmed : s.lastMs = 0)
    (hBelow : s.streamBytes + count < streamBlockBytes) :
    (s.recordBytes count nowMs).stalled checkMs quietMs = false := by
  unfold WalkClockState.recordBytes WalkClockState.stalled streamBlockBytes at *
  by_cases hZero : count = 0
  · simp [hZero, hUnarmed]
  · have hDiv1 : (s.streamBytes + count) / 65536 = 0 := Nat.div_eq_of_lt hBelow
    have hDiv0 : s.streamBytes / 65536 = 0 := Nat.div_eq_of_lt (by omega)
    simp [hZero, hDiv1, hDiv0, hUnarmed]

theorem block_crossing_arms_and_stalls_after_quiet
    (s : WalkClockState) (count nowMs quietMs : Nat)
    (hNow : 0 < nowMs)
    (hCross : (s.streamBytes + count) / streamBlockBytes > s.streamBytes / streamBlockBytes) :
    (s.recordBytes count nowMs).stalled (nowMs + quietMs + 1) quietMs = true := by
  unfold WalkClockState.recordBytes WalkClockState.stalled
  have hCountPos : count ≠ 0 := by
    intro hZero
    subst hZero
    simp at hCross
  simp only [hCountPos, ↓reduceIte, hCross]
  have hNe : nowMs ≠ 0 := by omega
  have hGt : nowMs + quietMs + 1 > nowMs + quietMs := by omega
  simp [hNe, hGt]

theorem sub_block_trickle_preserves_stall
    (s : WalkClockState) (trickle trickleAtMs nowMs quietMs : Nat)
    (hStalled : s.stalled nowMs quietMs = true)
    (hSameBlock : (s.streamBytes + trickle) / streamBlockBytes = s.streamBytes / streamBlockBytes) :
    (s.recordBytes trickle trickleAtMs).stalled nowMs quietMs = true := by
  unfold WalkClockState.recordBytes WalkClockState.stalled at *
  by_cases hZero : trickle = 0
  · simp [hZero, hStalled]
  · simp [hZero, hSameBlock, hStalled]

theorem kept_snapshot_never_drops_and_is_collected
    (ended : SessionEnd) (lost : Nat) (collected : Bool)
    (hKeep : keepGraph ended lost collected = true) :
    lost = 0 ∧ collected = true := by
  unfold keepGraph worthRepeating at hKeep
  cases collected with
  | false => simp at hKeep
  | true =>
    constructor
    · by_cases hLost : lost = 0
      · exact hLost
      · have hPos : lost > 0 := Nat.pos_of_ne_zero hLost
        simp [hPos] at hKeep
    · rfl

end SharpLsp.HeapBufferWalk
