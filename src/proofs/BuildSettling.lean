/-!
When is a build over? ([TEST-REACTIVITY-BUILD])

Models `observe` in `src/sharplsp/src/build_monitor.rs`: every output re-arms one timer, and the
timer announces the build when it runs out. A build is a list of writes, each with the pause
before the next one.
-/

namespace SharpLsp.BuildSettling

/-- What a build writes. `fileList` is MSBuild's own list, the last file of a build. -/
inductive Output where
  | assembly
  | fileList
  deriving DecidableEq, Repr

/-- `Output::quiet`, in milliseconds. -/
def quiet : Output → Nat
  | .assembly => 2000
  | .fileList => 500

/-- How often a sequence of writes is announced: the timer runs out in a pause as long as the
last write's quiet time, and always after the final write. -/
def announcements : List (Output × Nat) → Nat
  | [] => 0
  | [_] => 1
  | (out, pause) :: next :: rest =>
    (if quiet out ≤ pause then 1 else 0) + announcements (next :: rest)

/-- Sources and intermediate files arm nothing. -/
theorem nothing_built_nothing_announced : announcements [] = 0 := rfl

/-- A build whose files keep coming before its timer runs out is announced exactly once. -/
theorem one_build_announced_once (writes : List (Output × Nat)) (some : writes ≠ [])
    (steady : ∀ write ∈ writes, write.2 < quiet write.1) : announcements writes = 1 := by
  induction writes with
  | nil => exact absurd rfl some
  | cons write rest ih =>
    obtain ⟨out, pause⟩ := write
    cases rest with
    | nil => rfl
    | cons next rest =>
      have short : ¬ quiet out ≤ pause := Nat.not_le.mpr (steady (out, pause) (by simp))
      have tail := ih (by simp) fun write member => steady write (List.mem_cons_of_mem _ member)
      simp [announcements, short, tail]

/-- No build goes unannounced, whatever its pauses. -/
theorem every_build_announced (writes : List (Output × Nat)) (some : writes ≠ []) :
    1 ≤ announcements writes := by
  induction writes with
  | nil => exact absurd rfl some
  | cons write rest ih =>
    cases rest with
    | nil => exact Nat.le_refl 1
    | cons next rest => exact Nat.le_trans (ih (by simp)) (Nat.le_add_left _ _)

/-- The end marker never makes the editor wait longer than an assembly would. -/
theorem the_file_list_is_faster : quiet .fileList < quiet .assembly := by decide

end SharpLsp.BuildSettling
