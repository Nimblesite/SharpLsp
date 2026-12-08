/-!
Model of the lazy listing and full-symbol wait conditions in
`explorer_cache.rs`. Implements [PERF-PROGRESSIVE-LOAD].
-/

namespace SharpLsp.ExplorerReadAhead

set_option warningAsError true

structure State where
  modelReady : Bool
  pending : Nat

def publishModel (state : State) : State :=
  { state with modelReady := true }

def listingMayProceed (state : State) : Prop :=
  state.pending = 0 ∨ state.modelReady = true

def fullSymbolsMayProceed (state : State) : Prop :=
  state.pending = 0

theorem publicationReleasesListing (state : State) :
    listingMayProceed (publishModel state) := by
  exact Or.inr rfl

theorem publicationLeavesFullSymbolsWaiting (state : State) (active : 0 < state.pending) :
    ¬ fullSymbolsMayProceed (publishModel state) := by
  exact Nat.ne_of_gt active

theorem noPendingReadAheadLetsEitherRequestProceed (state : State) (settled : state.pending = 0) :
    listingMayProceed state ∧ fullSymbolsMayProceed state := by
  exact ⟨Or.inl settled, settled⟩

/-- Request classification for the pending `workspace/open` barrier in `SidecarManager`. -/
inductive RequestClass where
  | bootstrap
  | semantic
  deriving DecidableEq

/-- Counting-ticket barrier state for one compiler manager (`pending_workspace_opens`). -/
structure OpenGateState where
  pendingOpens : Nat
  shuttingDown : Bool

def requestMayEnter (gate : OpenGateState) (cls : RequestClass) : Prop :=
  cls = .bootstrap ∨ gate.pendingOpens = 0 ∨ gate.shuttingDown = true

def beginOpen (gate : OpenGateState) : OpenGateState :=
  { gate with pendingOpens := gate.pendingOpens + 1 }

def releaseOpen (gate : OpenGateState) : OpenGateState :=
  { gate with pendingOpens := gate.pendingOpens - 1 }

theorem bootstrapNeverDeadlocksOnPendingOpen (gate : OpenGateState) :
    requestMayEnter gate .bootstrap := by
  exact Or.inl rfl

theorem semanticCannotOvertakeScheduledOpen (gate : OpenGateState)
    (alive : gate.shuttingDown = false) :
    ¬ requestMayEnter (beginOpen gate) .semantic := by
  intro h
  rcases h with h | h | h
  · cases h
  · exact Nat.succ_ne_zero _ h
  · simp [beginOpen, alive] at h

theorem releasingSoleOpenRestoresSemantic (gate : OpenGateState) (idle : gate.pendingOpens = 0) :
    requestMayEnter (releaseOpen (beginOpen gate)) .semantic := by
  simp [requestMayEnter, releaseOpen, beginOpen, idle]

/-- Callers that already hold `lock_workspace()` (`request_holding_workspace`)
    never wait on `pendingOpens`, ruling out AB-BA deadlock when a concurrent
    `sharplsp/loadSolution` holds a ticket while waiting for `lock_workspace()`. -/
def holdingWorkspaceMayEnter (gate : OpenGateState) (cls : RequestClass) (holdingWorkspace : Bool) :
    Prop :=
  holdingWorkspace = true ∨ requestMayEnter gate cls

theorem workspaceHolderNeverDeadlocksOnConcurrentTicket (gate : OpenGateState) (cls : RequestClass) :
    holdingWorkspaceMayEnter (beginOpen gate) cls true := by
  exact Or.inl rfl

/-- Generation-scoped pending-open barrier matching `open_gate.rs`:
    only opens with `none` (unscoped) or `some currentGen` gate semantic requests. -/
def gatesAt (currentGen : Nat) : Option Nat → Bool
  | none => true
  | some g => decide (g = currentGen)

def genOpenPending (pending : List (Option Nat)) (currentGen : Nat) : Bool :=
  pending.any (gatesAt currentGen)

theorem supersededOpenNeverGatesNewSelection (oldGen newGen : Nat) (hNe : oldGen ≠ newGen) :
    genOpenPending [some oldGen] newGen = false := by
  simp [genOpenPending, gatesAt, hNe]

theorem currentSelectionOpenGatesSemantic (gen : Nat) :
    genOpenPending [some gen] gen = true := by
  simp [genOpenPending, gatesAt]

theorem unscopedOpenAlwaysGates (gen : Nat) :
    genOpenPending [none] gen = true := by
  simp [genOpenPending, gatesAt]

end SharpLsp.ExplorerReadAhead
