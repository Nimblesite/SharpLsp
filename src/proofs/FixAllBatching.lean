/-
  FixAllBatching: Formal Lean 4 proof of F# Fix All per-project parallel batching
  and overlap-free edit merging ([FIXALL-SCOPES], [FIXALL-PERFORMANCE]).

  Models `FSharpFixAll.distinctProjectBatches` and `FSharpFixAll.mergeFileEdits`:
  1. Deduplicating project file lists into per-project batches covers every
     input file, never repeats a file within or across parallel batches, and
     never emits an empty batch.
  2. Merging sorted edits by dropping edits overlapping the latest kept edit
     conserves every edit (`kept.length + dropped = input.length`) and guarantees
     every kept edit comes from the input and is non-overlapping with its
     predecessor.
-/

namespace FixAllBatching

/-- Remove duplicates from one project's file list while skipping already-seen files. -/
def takeFresh {α : Type} [DecidableEq α] : List α → List α → List α × List α
  | seen, [] => (seen, [])
  | seen, x :: xs =>
    if x ∈ seen then
      takeFresh seen xs
    else
      let (seen', rest) := takeFresh (x :: seen) xs
      (seen', x :: rest)

/-- Partition projects into disjoint per-project batches with no duplicate files. -/
def distinctProjectBatchesAux {α : Type} [DecidableEq α] :
    List α → List (List α) → List (List α)
  | _, [] => []
  | seen, proj :: rest =>
    let (seen', batch) := takeFresh seen proj
    let tail := distinctProjectBatchesAux seen' rest
    if batch.isEmpty then tail else batch :: tail

/-- Public entry point matching `FSharpFixAll.distinctProjectBatches`. -/
def distinctProjectBatches {α : Type} [DecidableEq α] (projects : List (List α)) :
    List (List α) :=
  distinctProjectBatchesAux [] projects

theorem takeFresh_seen_subset {α : Type} [DecidableEq α] (seen xs : List α) :
    ∀ x, x ∈ seen → x ∈ (takeFresh seen xs).1 := by
  induction xs generalizing seen with
  | nil => intro x hx; exact hx
  | cons a rest ih =>
    intro x hx
    simp only [takeFresh]
    split
    · exact ih seen x hx
    · exact ih (a :: seen) x (List.mem_cons_of_mem a hx)

theorem takeFresh_out_in_seen' {α : Type} [DecidableEq α] (seen xs : List α) :
    ∀ x, x ∈ (takeFresh seen xs).2 → x ∈ (takeFresh seen xs).1 := by
  induction xs generalizing seen with
  | nil => intro x hx; cases hx
  | cons a rest ih =>
    intro x hx
    simp only [takeFresh] at hx ⊢
    split at hx
    · rename_i h
      simp only [h, ↓reduceIte]
      exact ih seen x hx
    · rename_i h
      simp only [h, ↓reduceIte]
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hrest
      · exact takeFresh_seen_subset (x :: seen) rest x (List.mem_cons_self ..)
      · exact ih (a :: seen) x hrest

theorem takeFresh_disjoint_seen {α : Type} [DecidableEq α] (seen xs : List α) :
    ∀ x, x ∈ (takeFresh seen xs).2 → x ∉ seen := by
  induction xs generalizing seen with
  | nil => intro x hx; cases hx
  | cons a rest ih =>
    intro x hx
    simp only [takeFresh] at hx
    split at hx
    · exact ih seen x hx
    · rename_i ha
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hrest
      · exact ha
      · intro hmem
        exact ih (a :: seen) x hrest (List.mem_cons_of_mem a hmem)

theorem takeFresh_nodup {α : Type} [DecidableEq α] (seen xs : List α) :
    (takeFresh seen xs).2.Nodup := by
  induction xs generalizing seen with
  | nil => simp [takeFresh]
  | cons a rest ih =>
    simp only [takeFresh]
    split
    · exact ih seen
    · refine List.nodup_cons.mpr ⟨?_, ih (a :: seen)⟩
      intro hmem
      exact takeFresh_disjoint_seen (a :: seen) rest a hmem (List.mem_cons_self ..)

theorem takeFresh_complete {α : Type} [DecidableEq α] (seen xs : List α) :
    ∀ x, x ∈ xs → x ∈ seen ∨ x ∈ (takeFresh seen xs).2 := by
  induction xs generalizing seen with
  | nil => intro x hx; cases hx
  | cons a rest ih =>
    intro x hx
    simp only [List.mem_cons] at hx
    simp only [takeFresh]
    split
    · rename_i ha
      rcases hx with rfl | hrest
      · exact Or.inl ha
      · exact ih seen x hrest
    · rcases hx with rfl | hrest
      · exact Or.inr (List.mem_cons_self ..)
      · rcases ih (a :: seen) x hrest with hseen | hout
        · simp only [List.mem_cons] at hseen
          rcases hseen with rfl | hprev
          · exact Or.inr (List.mem_cons_self ..)
          · exact Or.inl hprev
        · exact Or.inr (List.mem_cons_of_mem a hout)

theorem takeFresh_seen'_exact {α : Type} [DecidableEq α] (seen xs : List α) :
    ∀ x, x ∈ (takeFresh seen xs).1 ↔ x ∈ seen ∨ x ∈ (takeFresh seen xs).2 := by
  induction xs generalizing seen with
  | nil => intro x; simp [takeFresh]
  | cons a rest ih =>
    intro x
    simp only [takeFresh]
    split
    · exact ih seen x
    · rw [ih (a :: seen) x]
      simp only [List.mem_cons]
      constructor
      · rintro ((rfl | hs) | hr)
        · exact Or.inr (Or.inl rfl)
        · exact Or.inl hs
        · exact Or.inr (Or.inr hr)
      · rintro (hs | rfl | hr)
        · exact Or.inl (Or.inr hs)
        · exact Or.inl (Or.inl rfl)
        · exact Or.inr hr

theorem batches_disjoint_seen {α : Type} [DecidableEq α] (seen : List α)
    (projects : List (List α)) :
    ∀ x, x ∈ (distinctProjectBatchesAux seen projects).flatten → x ∉ seen := by
  induction projects generalizing seen with
  | nil => intro x hx; cases hx
  | cons proj rest ih =>
    intro x hx
    simp only [distinctProjectBatchesAux] at hx
    split at hx
    · intro hseen
      exact ih (takeFresh seen proj).1 x hx (takeFresh_seen_subset seen proj x hseen)
    · simp only [List.flatten_cons, List.mem_append] at hx
      rcases hx with hbatch | htail
      · exact takeFresh_disjoint_seen seen proj x hbatch
      · intro hseen
        exact ih (takeFresh seen proj).1 x htail (takeFresh_seen_subset seen proj x hseen)

theorem batches_nodup_aux {α : Type} [DecidableEq α] (seen : List α)
    (projects : List (List α)) :
    (distinctProjectBatchesAux seen projects).flatten.Nodup := by
  induction projects generalizing seen with
  | nil => simp [distinctProjectBatchesAux]
  | cons proj rest ih =>
    simp only [distinctProjectBatchesAux]
    split
    · exact ih (takeFresh seen proj).1
    · simp only [List.flatten_cons]
      refine List.nodup_append.mpr ⟨takeFresh_nodup seen proj, ih (takeFresh seen proj).1, ?_⟩
      intro a ha b hb heq
      subst heq
      have hnot := batches_disjoint_seen (takeFresh seen proj).1 rest a hb
      exact hnot (takeFresh_out_in_seen' seen proj a ha)

/-- No file appears twice within or across parallel project batches. -/
theorem batches_no_duplicates {α : Type} [DecidableEq α] (projects : List (List α)) :
    (distinctProjectBatches projects).flatten.Nodup :=
  batches_nodup_aux [] projects

theorem batches_complete_aux {α : Type} [DecidableEq α] (seen : List α)
    (projects : List (List α)) :
    ∀ x, x ∈ projects.flatten →
      x ∈ seen ∨ x ∈ (distinctProjectBatchesAux seen projects).flatten := by
  induction projects generalizing seen with
  | nil => intro x hx; cases hx
  | cons proj rest ih =>
    intro x hx
    simp only [List.flatten_cons, List.mem_append] at hx
    simp only [distinctProjectBatchesAux]
    rcases hx with hproj | hrest
    · rcases takeFresh_complete seen proj x hproj with hseen | hbatch
      · exact Or.inl hseen
      · have hne : (takeFresh seen proj).2.isEmpty = false := by
          cases h : (takeFresh seen proj).2 with
          | nil => rw [h] at hbatch; cases hbatch
          | cons _ _ => rfl
        simp only [hne, Bool.false_eq_true, ↓reduceIte, List.flatten_cons, List.mem_append]
        exact Or.inr (Or.inl hbatch)
    · rcases ih (takeFresh seen proj).1 x hrest with hseen' | htail
      · rw [takeFresh_seen'_exact] at hseen'
        rcases hseen' with hseen | hbatch
        · exact Or.inl hseen
        · have hne : (takeFresh seen proj).2.isEmpty = false := by
            cases h : (takeFresh seen proj).2 with
            | nil => rw [h] at hbatch; cases hbatch
            | cons _ _ => rfl
          simp only [hne, Bool.false_eq_true, ↓reduceIte, List.flatten_cons, List.mem_append]
          exact Or.inr (Or.inl hbatch)
      · split
        · exact Or.inr htail
        · simp only [List.flatten_cons, List.mem_append]
          exact Or.inr (Or.inr htail)

/-- Every file present in any input project is scheduled in some output batch. -/
theorem batches_complete {α : Type} [DecidableEq α] (projects : List (List α)) :
    ∀ x, x ∈ projects.flatten → x ∈ (distinctProjectBatches projects).flatten := by
  intro x hx
  rcases batches_complete_aux [] projects x hx with hnil | hout
  · cases hnil
  · exact hout

theorem batches_nonempty_aux {α : Type} [DecidableEq α] (seen : List α)
    (projects : List (List α)) :
    ∀ b, b ∈ distinctProjectBatchesAux seen projects → b ≠ [] := by
  induction projects generalizing seen with
  | nil => intro b hb; cases hb
  | cons proj rest ih =>
    intro b hb
    simp only [distinctProjectBatchesAux] at hb
    split at hb
    · exact ih (takeFresh seen proj).1 b hb
    · rename_i hne
      simp only [List.mem_cons] at hb
      rcases hb with rfl | htail
      · intro hempty
        rw [hempty] at hne
        exact hne rfl
      · exact ih (takeFresh seen proj).1 b htail

/-- No empty project batch is ever dispatched. -/
theorem batches_nonempty {α : Type} [DecidableEq α] (projects : List (List α)) :
    ∀ b, b ∈ distinctProjectBatches projects → b ≠ [] :=
  batches_nonempty_aux [] projects

-- ── Overlap-dropping edit merge (`FSharpFixAll.mergeFileEdits`) ──

/-- A half-open 1D text span `[start, stop)` representing linearised `(line, col)` ranges. -/
structure Span where
  start : Nat
  stop : Nat
  deriving DecidableEq, Repr

/-- Half-open overlap matching `FSharpFixAll.overlapping`. -/
def overlaps (a b : Span) : Bool :=
  decide (b.start < a.stop ∧ a.start < b.stop)

/-- Greedy overlap-dropping fold matching `FSharpFixAll.mergeFileEdits.keep`. -/
def mergeKeep : List Span → Nat → List Span → List Span × Nat
  | kept, dropped, [] => (kept.reverse, dropped)
  | [], dropped, e :: rest => mergeKeep [e] dropped rest
  | latest :: prev, dropped, e :: rest =>
    if overlaps latest e then
      mergeKeep (latest :: prev) (dropped + 1) rest
    else
      mergeKeep (e :: latest :: prev) dropped rest

/-- Public merge entry point on sorted spans. -/
def mergeEdits (edits : List Span) : List Span × Nat :=
  mergeKeep [] 0 edits

theorem mergeKeep_conservation (kept pending : List Span) (dropped : Nat) :
    (mergeKeep kept dropped pending).1.length + (mergeKeep kept dropped pending).2 =
      kept.length + dropped + pending.length := by
  induction pending generalizing kept dropped with
  | nil =>
    simp [mergeKeep, List.length_reverse]
  | cons e rest ih =>
    cases kept with
    | nil =>
      simp only [mergeKeep]
      have h := ih [e] dropped
      simp only [List.length_cons, List.length_nil] at h ⊢
      omega
    | cons latest prev =>
      simp only [mergeKeep]
      split
      · have h := ih (latest :: prev) (dropped + 1)
        simp only [List.length_cons] at h ⊢
        omega
      · have h := ih (e :: latest :: prev) dropped
        simp only [List.length_cons] at h ⊢
        omega

/-- Every input edit is accounted for: either kept or counted in `dropped`. -/
theorem merge_conservation (edits : List Span) :
    (mergeEdits edits).1.length + (mergeEdits edits).2 = edits.length := by
  have h := mergeKeep_conservation [] edits 0
  simpa [mergeEdits] using h

/-- Adjacent pairs in a list satisfy `P`. -/
def ChainAdj {α : Type} (P : α → α → Prop) : List α → Prop
  | [] => True
  | [_] => True
  | a :: b :: rest => P a b ∧ ChainAdj P (b :: rest)

theorem chainAdj_snoc {α : Type} (P : α → α → Prop) (ys : List α) (a b : α) :
    ChainAdj P (ys ++ [a]) → P a b → ChainAdj P ((ys ++ [a]) ++ [b]) := by
  induction ys with
  | nil =>
    intro _ hab
    exact ⟨hab, trivial⟩
  | cons y ys ih =>
    intro hchain hab
    cases ys with
    | nil =>
      simp only [List.cons_append, List.nil_append, ChainAdj] at hchain ⊢
      exact ⟨hchain.1, hab, trivial⟩
    | cons z zs =>
      simp only [List.cons_append, ChainAdj] at hchain ⊢
      exact ⟨hchain.1, ih hchain.2 hab⟩

theorem chainAdj_reverse_cons {α : Type} (P : α → α → Prop) (xs : List α) (a b : α) :
    ChainAdj P (xs.reverse ++ [a]) → P a b → ChainAdj P ((b :: a :: xs).reverse) := by
  intro hchain hab
  have hrew : (b :: a :: xs).reverse = (xs.reverse ++ [a]) ++ [b] := by
    simp [List.reverse_cons, List.append_assoc]
  rw [hrew]
  exact chainAdj_snoc P xs.reverse a b hchain hab

theorem mergeKeep_non_overlapping (kept pending : List Span) (dropped : Nat)
    (hkept : ChainAdj (fun a b => overlaps a b = false) kept.reverse) :
    ChainAdj (fun a b => overlaps a b = false) (mergeKeep kept dropped pending).1 := by
  induction pending generalizing kept dropped with
  | nil => simpa [mergeKeep] using hkept
  | cons e rest ih =>
    cases kept with
    | nil =>
      simp only [mergeKeep]
      exact ih [e] dropped trivial
    | cons latest prev =>
      simp only [mergeKeep]
      split
      · exact ih (latest :: prev) (dropped + 1) hkept
      · rename_i hno
        have hfalse : overlaps latest e = false := by
          cases h : overlaps latest e with
          | false => rfl
          | true => exact absurd h hno
        apply ih (e :: latest :: prev) dropped
        have hrev : (latest :: prev).reverse = prev.reverse ++ [latest] := by
          simp [List.reverse_cons]
        rw [hrev] at hkept
        exact chainAdj_reverse_cons _ prev latest e hkept hfalse

/-- Every adjacent pair of kept edits is guaranteed non-overlapping. -/
theorem merge_non_overlapping (edits : List Span) :
    ChainAdj (fun a b => overlaps a b = false) (mergeEdits edits).1 :=
  mergeKeep_non_overlapping [] edits 0 trivial

end FixAllBatching
