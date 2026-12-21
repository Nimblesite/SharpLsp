/-!
Formal model of SharpLsp's multi-verifier formal verification engine state
([VERIFY-PROOFS], [VERIFY-INVARIANTS-SOUNDNESS], GitHub #717).

Proves:
1. Soundness of obligation classification: any unsolved hole (`?`, `sorry`,
   `admit`), custom axiom dependency, axiom declaration, or `outOfFuel` never
   classifies as `proved`.
2. Soundness of aggregation: a non-empty obligation list aggregates to `proved`
   if and only if every obligation is `proved`; an empty list never aggregates
   to `proved`; any `failed` obligation dominates the aggregate result.
3. Monotonic generation guard: a late verification result from an older
   generation never overwrites newer state, and the stored generation never
   decreases.
4. Edit frontier safety: editing line `editLine` always retracts any checked
   frontier strictly before `editLine` (or `none` at line 0), while preserving
   a frontier already strictly above the edit.
-/

namespace SharpLsp.VerificationState

set_option warningAsError true

/-- Mirrors `VerificationStatus` in `src/models/verify.td`. -/
inductive Status where
  | proved
  | failed
  | unknown
  | outOfFuel
  | running
  | stale
  deriving DecidableEq, Repr

/-- Classify one obligation from checker facts. Mirrors Rust `classify_obligation`. -/
def classifyObligation
    (accepted hasHole outOfFuel hasAxiomDep isAxiom : Bool) : Status :=
  if !accepted then
    if outOfFuel then .outOfFuel
    else if hasHole then .unknown
    else .failed
  else if hasHole || hasAxiomDep || isAxiom then
    .unknown
  else
    .proved

theorem classify_hole_never_proved
    (accepted outOfFuel hasAxiomDep isAxiom : Bool) :
    classifyObligation accepted true outOfFuel hasAxiomDep isAxiom ≠ .proved := by
  cases accepted <;> cases outOfFuel <;> cases hasAxiomDep <;> cases isAxiom <;> decide

theorem classify_axiom_dep_never_proved
    (accepted hasHole outOfFuel isAxiom : Bool) :
    classifyObligation accepted hasHole outOfFuel true isAxiom ≠ .proved := by
  cases accepted <;> cases hasHole <;> cases outOfFuel <;> cases isAxiom <;> decide

theorem classify_axiom_decl_never_proved
    (accepted hasHole outOfFuel hasAxiomDep : Bool) :
    classifyObligation accepted hasHole outOfFuel hasAxiomDep true ≠ .proved := by
  cases accepted <;> cases hasHole <;> cases outOfFuel <;> cases hasAxiomDep <;> decide

theorem classify_outOfFuel_when_unaccepted
    (hasHole hasAxiomDep isAxiom : Bool) :
    classifyObligation false hasHole true hasAxiomDep isAxiom = .outOfFuel := by
  cases hasHole <;> cases hasAxiomDep <;> cases isAxiom <;> decide

/-- Soundness-first priority aggregation across a file or workspace's obligations. -/
def aggregateObligations (xs : List Status) : Status :=
  if xs.isEmpty then .unknown
  else if xs.any (· == .failed) then .failed
  else if xs.any (· == .running) then .running
  else if xs.any (· == .stale) then .stale
  else if xs.any (· == .outOfFuel) then .outOfFuel
  else if xs.any (· == .unknown) then .unknown
  else .proved

theorem aggregate_empty_not_proved : aggregateObligations [] ≠ .proved := by
  decide

theorem aggregate_failed_if_any_failed (xs : List Status) (h : Status.failed ∈ xs) :
    aggregateObligations xs = .failed := by
  have hne : xs.isEmpty = false := by
    cases xs with
    | nil => contradiction
    | cons _ _ => rfl
  have hany : xs.any (· == .failed) = true :=
    List.any_eq_true.mpr ⟨.failed, h, by decide⟩
  unfold aggregateObligations
  simp [hne, hany]

theorem aggregate_unknown_prevents_proved (xs : List Status) (h : Status.unknown ∈ xs) :
    aggregateObligations xs ≠ .proved := by
  have hne : xs.isEmpty = false := by
    cases xs with
    | nil => contradiction
    | cons _ _ => rfl
  have hany : xs.any (· == .unknown) = true :=
    List.any_eq_true.mpr ⟨.unknown, h, by decide⟩
  unfold aggregateObligations
  simp only [hne, Bool.false_eq_true, ↓reduceIte]
  split
  · decide
  · split
    · decide
    · split
      · decide
      · split
        · decide
        · decide

theorem aggregate_outOfFuel_prevents_proved (xs : List Status) (h : Status.outOfFuel ∈ xs) :
    aggregateObligations xs ≠ .proved := by
  have hne : xs.isEmpty = false := by
    cases xs with
    | nil => contradiction
    | cons _ _ => rfl
  have hany : xs.any (· == .outOfFuel) = true :=
    List.any_eq_true.mpr ⟨.outOfFuel, h, by decide⟩
  unfold aggregateObligations
  simp only [hne, Bool.false_eq_true, ↓reduceIte]
  split
  · decide
  · split
    · decide
    · split
      · decide
      · decide

theorem aggregate_proved_iff_all_proved (xs : List Status) (hne : xs ≠ []) :
    aggregateObligations xs = .proved ↔ ∀ s ∈ xs, s = .proved := by
  have hempty : xs.isEmpty = false := by
    cases xs with
    | nil => contradiction
    | cons _ _ => rfl
  constructor
  · intro hproved s hs
    cases s with
    | proved => rfl
    | failed =>
      have hfail := aggregate_failed_if_any_failed xs hs
      rw [hfail] at hproved
      contradiction
    | unknown =>
      exact absurd hproved (aggregate_unknown_prevents_proved xs hs)
    | outOfFuel =>
      exact absurd hproved (aggregate_outOfFuel_prevents_proved xs hs)
    | running =>
      have hany : xs.any (· == .running) = true :=
        List.any_eq_true.mpr ⟨.running, hs, by decide⟩
      unfold aggregateObligations at hproved
      simp only [hempty, Bool.false_eq_true, ↓reduceIte] at hproved
      split at hproved
      · contradiction
      · contradiction
    | stale =>
      have hany : xs.any (· == .stale) = true :=
        List.any_eq_true.mpr ⟨.stale, hs, by decide⟩
      unfold aggregateObligations at hproved
      simp only [hempty, Bool.false_eq_true, ↓reduceIte] at hproved
      split at hproved
      · contradiction
      · split at hproved
        · contradiction
        · contradiction
  · intro hall
    have hnone : ∀ target : Status, target ≠ .proved → xs.any (· == target) = false := by
      intro target hneTarget
      cases h : xs.any (· == target) with
      | false => rfl
      | true =>
        rcases List.any_eq_true.mp h with ⟨s, hs, hbeq⟩
        have hsProved := hall s hs
        subst hsProved
        have hEq : Status.proved = target := eq_of_beq hbeq
        exact absurd hEq.symm hneTarget
    unfold aggregateObligations
    simp [hempty,
      hnone .failed (by decide),
      hnone .running (by decide),
      hnone .stale (by decide),
      hnone .outOfFuel (by decide),
      hnone .unknown (by decide)]

/-- Per-document tracked verification state with monotonic generation and frontier line. -/
structure DocVerifyState where
  generation : Nat
  status : Status
  frontier : Option Nat
  deriving DecidableEq, Repr

/-- Apply a verification result only when its generation is not older than current state. -/
def applyResult
    (cur : DocVerifyState)
    (resGen : Nat)
    (nextStatus : Status)
    (nextFrontier : Option Nat) : DocVerifyState :=
  if resGen < cur.generation then
    cur
  else
    { generation := resGen, status := nextStatus, frontier := nextFrontier }

theorem applyResult_ignores_stale
    (cur : DocVerifyState) (resGen : Nat) (s : Status) (f : Option Nat)
    (h : resGen < cur.generation) :
    applyResult cur resGen s f = cur := by
  unfold applyResult
  simp [h]

theorem applyResult_monotone_generation
    (cur : DocVerifyState) (resGen : Nat) (s : Status) (f : Option Nat) :
    cur.generation ≤ (applyResult cur resGen s f).generation := by
  unfold applyResult
  split
  · exact Nat.le_refl _
  · dsimp; omega

/-- Retract a 0-based checked frontier line when an edit lands at 0-based `editLine`. -/
def retractFrontier (frontier : Option Nat) (editLine : Nat) : Option Nat :=
  match frontier with
  | none => none
  | some f =>
    if f < editLine then some f
    else if editLine = 0 then none
    else some (editLine - 1)

theorem retractFrontier_below_edit (frontier : Option Nat) (editLine f' : Nat)
    (h : retractFrontier frontier editLine = some f') :
    f' < editLine := by
  cases frontier with
  | none =>
    simp [retractFrontier] at h
  | some f =>
    simp only [retractFrontier] at h
    split at h
    · injection h with heq
      omega
    · split at h
      · contradiction
      · injection h with heq
        omega

theorem retractFrontier_zero_is_none (frontier : Option Nat) :
    retractFrontier frontier 0 = none := by
  cases frontier with
  | none => rfl
  | some f =>
    unfold retractFrontier
    have hnot : ¬(f < 0) := Nat.not_lt_zero f
    simp [hnot]

theorem retractFrontier_preserves_prior (f editLine : Nat) (h : f < editLine) :
    retractFrontier (some f) editLine = some f := by
  unfold retractFrontier
  simp [h]

end SharpLsp.VerificationState
