/-!
Model of the Unix process-group checks in the Rust supervisor and the .NET
parent-death watcher. Implements [SIDECAR-PROCESS-TREE].
-/

namespace SharpLsp.ProcessGroupOwnership

set_option warningAsError true

/-- The child PID is only available while the supervisor owns its handle. -/
def hostTarget (child : Option Nat) (observedGroup : Nat) : Option Nat :=
  match child with
  | none => none
  | some pid => if 0 < pid ∧ observedGroup = pid then some pid else none

theorem hostSignalsOnlyItsChildsGroup (child : Option Nat) (observedGroup target : Nat)
    (signalled : hostTarget child observedGroup = some target) :
    child = some target ∧ observedGroup = target ∧ 0 < target := by
  cases child with
  | none => simp [hostTarget] at signalled
  | some pid =>
      simp only [hostTarget] at signalled
      split at signalled
      next owned =>
        injection signalled with same
        subst target
        exact ⟨rfl, owned.2, owned.1⟩
      next => cases signalled

def orphanTarget (host observedParent self observedGroup : Nat) : Option Nat :=
  if host = observedParent then none else hostTarget (some self) observedGroup

theorem sidecarSignalsOnlyItsOwnGroupAfterHostLoss (host parent self group target : Nat)
    (signalled : orphanTarget host parent self group = some target) :
    host ≠ parent ∧ group = self ∧ target = self := by
  simp only [orphanTarget] at signalled
  split at signalled
  next => cases signalled
  next lost =>
    obtain ⟨owned, same, _⟩ := hostSignalsOnlyItsChildsGroup (some self) group target signalled
    injection owned with selfIsTarget
    exact ⟨lost, same.trans selfIsTarget.symm, selfIsTarget.symm⟩

/-- Waiting without reaping retains child ownership. Reaping releases the PID. -/
inductive ExitState where
  | running
  | exited (child : Nat)
  | reaped

def gracefulTarget (state : ExitState) (verifiedGroup : Nat) : Option Nat :=
  match state with
  | .exited child => hostTarget (some child) verifiedGroup
  | _ => none

theorem gracefulCleanupSignalsOnlyAfterExitBeforeReaping
    (state : ExitState) (verifiedGroup target : Nat)
    (signalled : gracefulTarget state verifiedGroup = some target) :
    state = .exited target ∧ verifiedGroup = target ∧ 0 < target := by
  cases state with
  | running => simp [gracefulTarget] at signalled
  | reaped => simp [gracefulTarget] at signalled
  | exited child =>
    obtain ⟨owned, same, positive⟩ := hostSignalsOnlyItsChildsGroup
      (some child) verifiedGroup target signalled
    injection owned with childIsTarget
    exact ⟨congrArg ExitState.exited childIsTarget, same, positive⟩

end SharpLsp.ProcessGroupOwnership
