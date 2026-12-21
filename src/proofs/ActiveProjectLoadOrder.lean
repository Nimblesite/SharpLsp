/-!
Formal verification of active-editor-first progressive project load ordering.
Implements [PERF-PROGRESSIVE-LOAD].

Mirrors `ProjectLoadOrder.Order` in
`src/sidecars/SharpLsp.Sidecar.Common/Solutions/ProjectLoadOrder.cs`.

Proves:
  1. `order_preserves_membership`: every project appears in the prioritized
     order if and only if it appeared in the input list (no projects dropped
     or fabricated).
  2. `order_preserves_length` & `orderProjects_preserves_length`: when the
     input has no duplicates, `orderProjects` produces an output of the exact
     same length for ANY closure function (even with duplicates), mirroring
     `CollectClosure`'s `visited` deduplication.
  3. `owner_loads_first`: whenever the active editor's owning project belongs
     to the solution, it is the first element of the load order.
  4. `references_precede_unrelated`: every project in the owner's reference
     closure precedes every unrelated project in the load order.
  5. `fallback_preserves_declaration_order`: when no project owns the active
     document, the load order equals the input declaration order verbatim.
-/

namespace SharpLsp.ActiveProjectLoadOrder

set_option warningAsError true

/-- Combine the owner's priority closure with the remaining projects in declaration order. -/
def prioritize [DecidableEq α] (projects : List α) (priority : List α) : List α :=
  priority ++ projects.filter (fun p => decide (p ∉ priority))

/-- Deduplicate a list while keeping first occurrences, matching `CollectClosure`'s `visited` set. -/
def dedup [DecidableEq α] : List α → List α
  | [] => []
  | x :: xs => x :: (dedup xs).filter (fun y => decide (y ≠ x))

private theorem mem_dedup [DecidableEq α] (xs : List α) (x : α) :
    x ∈ dedup xs ↔ x ∈ xs := by
  induction xs with
  | nil => simp [dedup]
  | cons a rest ih =>
    simp only [dedup, List.mem_cons, List.mem_filter, decide_eq_true_eq, ih]
    by_cases h : x = a
    · subst h; simp
    · simp [h]

private theorem dedup_nodup [DecidableEq α] (xs : List α) : (dedup xs).Nodup := by
  induction xs with
  | nil => simp [dedup]
  | cons a rest ih =>
    simp only [dedup]
    refine List.nodup_cons.mpr ⟨?_, ih.filter _⟩
    simp

/-- Full load order given optional owner and its reference closure (deduplicated). -/
def orderProjects [DecidableEq α] (projects : List α)
    (owner : Option α) (closure : α → List α) : List α :=
  match owner with
  | none => projects
  | some o =>
    if o ∈ projects then
      prioritize projects (dedup (o :: (closure o).filter (fun p => decide (p ∈ projects ∧ p ≠ o))))
    else projects

theorem order_preserves_membership [DecidableEq α]
    (projects priority : List α)
    (hSub : ∀ x ∈ priority, x ∈ projects) (x : α) :
    x ∈ prioritize projects priority ↔ x ∈ projects := by
  unfold prioritize
  simp only [List.mem_append, List.mem_filter, decide_eq_true_eq]
  constructor
  · rintro (hP | ⟨hIn, _⟩)
    · exact hSub x hP
    · exact hIn
  · intro hIn
    by_cases hP : x ∈ priority
    · exact Or.inl hP
    · exact Or.inr ⟨hIn, hP⟩

private theorem count_filter_not_mem [DecidableEq α]
    (xs ys : List α) (hNodupX : xs.Nodup) (hNodupY : ys.Nodup)
    (hSub : ∀ z ∈ ys, z ∈ xs) :
    ys.length + (xs.filter (fun p => decide (p ∉ ys))).length = xs.length := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => rfl
    | cons y rest =>
      have := hSub y (by simp)
      simp at this
  | cons a rest ih =>
    have ⟨hNotIn, hNodupRest⟩ := List.nodup_cons.mp hNodupX
    by_cases hA : a ∈ ys
    · simp only [List.filter_cons, decide_eq_true_eq, hA, not_true_eq_false, ↓reduceIte]
      have hEraseNodup : (ys.erase a).Nodup := hNodupY.erase a
      have hEraseLen : (ys.erase a).length + 1 = ys.length := by
        have := List.length_erase_of_mem hA
        have hPos : 0 < ys.length := List.length_pos_of_mem hA
        omega
      have hSubRest : ∀ z ∈ ys.erase a, z ∈ rest := by
        intro z hz
        have hNe : z ≠ a := by
          intro hEq
          subst hEq
          exact (List.Nodup.not_mem_erase hNodupY) hz
        exact (List.mem_cons.mp (hSub z (List.mem_of_mem_erase hz))).resolve_left hNe
      have hFilterEq :
          rest.filter (fun p => decide (p ∉ ys)) = rest.filter (fun p => decide (p ∉ ys.erase a)) := by
        apply List.filter_congr
        intro p hp
        have hNe : p ≠ a := fun hEq => hNotIn (hEq ▸ hp)
        simp [List.mem_erase_of_ne hNe]
      rw [hFilterEq]
      have hStep := ih (ys.erase a) hNodupRest hEraseNodup hSubRest
      simp only [List.length_cons]
      omega
    · simp only [List.filter_cons, decide_eq_true_eq, hA, not_false_eq_true, ↓reduceIte, List.length_cons]
      have hSubRest : ∀ z ∈ ys, z ∈ rest := by
        intro z hz
        have hNe : z ≠ a := fun hEq => hA (hEq ▸ hz)
        exact (List.mem_cons.mp (hSub z hz)).resolve_left hNe
      have hStep := ih ys hNodupRest hNodupY hSubRest
      omega

theorem order_preserves_length [DecidableEq α]
    (projects priority : List α)
    (hNodupP : projects.Nodup) (hNodupPri : priority.Nodup)
    (hSub : ∀ x ∈ priority, x ∈ projects) :
    (prioritize projects priority).length = projects.length := by
  unfold prioritize
  rw [List.length_append]
  exact count_filter_not_mem projects priority hNodupP hNodupPri hSub

/-- `orderProjects` preserves length unconditionally for any `closure` when `projects.Nodup`. -/
theorem orderProjects_preserves_length [DecidableEq α]
    (projects : List α) (owner : Option α) (closure : α → List α)
    (hNodupP : projects.Nodup) :
    (orderProjects projects owner closure).length = projects.length := by
  cases owner with
  | none => rfl
  | some o =>
    simp only [orderProjects]
    split
    · rename_i hIn
      apply order_preserves_length projects _ hNodupP (dedup_nodup _)
      intro x hx
      rw [mem_dedup] at hx
      simp only [List.mem_cons, List.mem_filter, decide_eq_true_eq] at hx
      rcases hx with rfl | ⟨_, hMem, _⟩
      · exact hIn
      · exact hMem
    · rfl

theorem owner_loads_first [DecidableEq α]
    (projects : List α) (o : α) (closure : α → List α)
    (hIn : o ∈ projects) :
    (orderProjects projects (some o) closure).head? = some o := by
  unfold orderProjects prioritize dedup
  simp [hIn]

theorem references_precede_unrelated [DecidableEq α]
    (projects priority : List α) (refItem otherItem : α)
    (hRef : refItem ∈ priority)
    (hOther : otherItem ∈ projects)
    (hNotPri : otherItem ∉ priority) :
    ∃ i j : Nat, i < j ∧
      (prioritize projects priority)[i]? = some refItem ∧
      (prioritize projects priority)[j]? = some otherItem := by
  unfold prioritize
  have ⟨i, hi, hEqI⟩ := List.mem_iff_getElem.mp hRef
  have hOtherFilt : otherItem ∈ projects.filter (fun p => decide (p ∉ priority)) := by
    simp [hOther, hNotPri]
  have ⟨k, hk, hEqK⟩ := List.mem_iff_getElem.mp hOtherFilt
  refine ⟨i, priority.length + k, by omega, ?_, ?_⟩
  · rw [List.getElem?_append_left hi, List.getElem?_eq_getElem hi, hEqI]
  · rw [List.getElem?_append_right (Nat.le_add_right _ _)]
    have hSub : priority.length + k - priority.length = k := Nat.add_sub_cancel_left _ _
    rw [hSub, List.getElem?_eq_getElem hk, hEqK]

theorem fallback_preserves_declaration_order [DecidableEq α]
    (projects : List α) (closure : α → List α) :
    orderProjects projects none closure = projects := rfl

end SharpLsp.ActiveProjectLoadOrder
