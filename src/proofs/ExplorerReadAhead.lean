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

end SharpLsp.ExplorerReadAhead
