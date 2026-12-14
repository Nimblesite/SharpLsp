/-!
Formal model of folder-workspace rescan detection and cross-watcher rescan
coalescing ([DIAG-LSP-REFRESH], GitHub #694).

Proves:
1. Any project of a compiler's language added anywhere under an opened folder
   (including inside an already-existing subdirectory when the compiler loaded
   nothing) triggers a reload on rescan.
2. Any project of another language added or edited under the folder never
   triggers a reload for this compiler.
3. Removing any project of the compiler's language triggers a reload.
4. An idle rescan (no input changed) triggers zero reloads, zero request
   cancellations, and zero semantic-memo invalidations, even for a burst of
   `n + 1` simultaneous watcher overflows.
5. A burst of `n + 1` simultaneous watcher overflows within one quiet window
   coalesces into exactly one rescan pass.
-/

namespace SharpLsp.WatcherRescan

set_option warningAsError true

structure FolderProject (Key Kind : Type) where
  key : Key
  kind : Kind
  modifiedAfter : Bool
  deriving DecidableEq

def hasKey {Key Kind : Type} (projects : List (FolderProject Key Kind)) (k : Key) : Prop :=
  ∃ p ∈ projects, p.key = k

/-- Matches `diff_folder_projects` in `src/sharplsp/src/pull_diagnostics/relevance.rs`. -/
def folderChanged {Key Kind : Type}
    (recorded current : List (FolderProject Key Kind)) (target : Kind) : Prop :=
  (∃ p ∈ current, p.kind = target ∧ (¬ hasKey recorded p.key ∨ p.modifiedAfter = true)) ∨
  (∃ p ∈ recorded, p.kind = target ∧ ¬ hasKey current p.key)

/-- Adding a new project of `target` kind anywhere under the folder (even when
    `recorded = []`, an empty-graph compiler) always triggers a reload. -/
theorem addedProjectTriggersReload {Key Kind : Type}
    (recorded current : List (FolderProject Key Kind))
    (added : FolderProject Key Kind) (target : Kind)
    (sameKind : added.kind = target)
    (fresh : ¬ hasKey recorded added.key) :
    folderChanged recorded (added :: current) target := by
  exact Or.inl ⟨added, List.mem_cons_self, sameKind, Or.inl fresh⟩

/-- Empty-graph specialization: a compiler that loaded nothing reloads as soon
    as a project of its language appears in any subdirectory. -/
theorem emptyGraphReloadsOnNewProject {Key Kind : Type}
    (added : FolderProject Key Kind) (target : Kind)
    (sameKind : added.kind = target) :
    folderChanged ([] : List (FolderProject Key Kind)) [added] target := by
  apply addedProjectTriggersReload [] [] added target sameKind
  rintro ⟨p, hp, _⟩
  exact List.not_mem_nil hp

/-- Removing a recorded project of `target` kind always triggers a reload. -/
theorem removedProjectTriggersReload {Key Kind : Type}
    (recorded current : List (FolderProject Key Kind))
    (removed : FolderProject Key Kind) (target : Kind)
    (sameKind : removed.kind = target)
    (absent : ¬ hasKey current removed.key) :
    folderChanged (removed :: recorded) current target := by
  exact Or.inr ⟨removed, List.mem_cons_self, sameKind, absent⟩

/-- An unmodified snapshot never triggers a reload. -/
theorem identicalUnmodifiedSnapshotNeverReloads {Key Kind : Type}
    (projects : List (FolderProject Key Kind)) (target : Kind)
    (unmodified : ∀ p ∈ projects, p.modifiedAfter = false) :
    ¬ folderChanged projects projects target := by
  rintro (⟨p, hp, _, hnew | hmod⟩ | ⟨p, hp, _, habs⟩)
  · exact hnew ⟨p, hp, rfl⟩
  · have hfalse := unmodified p hp
    rw [hfalse] at hmod
    cases hmod
  · exact habs ⟨p, hp, rfl⟩

/-- Adding a project of another language to an unchanged snapshot never triggers
    a reload for `target`. -/
theorem otherLanguageProjectNeverReloads {Key Kind : Type}
    (projects : List (FolderProject Key Kind))
    (other : FolderProject Key Kind) (target : Kind)
    (diffKind : other.kind ≠ target)
    (unmodified : ∀ p ∈ projects, p.modifiedAfter = false) :
    ¬ folderChanged projects (other :: projects) target := by
  rintro (⟨p, hp, hkind, hnew | hmod⟩ | ⟨p, hp, _, habs⟩)
  · rcases List.mem_cons.mp hp with rfl | hp'
    · exact diffKind hkind
    · exact hnew ⟨p, hp', rfl⟩
  · rcases List.mem_cons.mp hp with rfl | hp'
    · exact diffKind hkind
    · have hfalse := unmodified p hp'
      rw [hfalse] at hmod
      cases hmod
  · exact habs ⟨p, List.mem_cons_of_mem _ hp, rfl⟩

/-- Effects of applying one rescan check when inputs changed (`changed = true`)
    versus an idle rescan (`changed = false`). -/
structure RescanEffects where
  reloads : Nat
  cancellations : Nat
  memoInvalidations : Nat
  deriving DecidableEq

/-- A burst of `watchers` simultaneous rescans within one quiet window
    coalesces into `coalescedPasses watchers` checks (0 if empty, 1 if non-empty). -/
def coalescedPasses (watchers : Nat) : Nat :=
  match watchers with
  | 0 => 0
  | _ + 1 => 1

def burstEffects (watchers : Nat) (inputsChanged : Bool) : RescanEffects :=
  let passes := coalescedPasses watchers
  if inputsChanged then
    { reloads := passes, cancellations := passes, memoInvalidations := passes }
  else
    { reloads := 0, cancellations := 0, memoInvalidations := 0 }

theorem idleBurstCausesZeroDisruption (watchers : Nat) :
    burstEffects watchers false = { reloads := 0, cancellations := 0, memoInvalidations := 0 } := by
  rfl

theorem activeBurstCoalescesToOnePass (extraWatchers : Nat) :
    burstEffects (extraWatchers + 1) true =
      { reloads := 1, cancellations := 1, memoInvalidations := 1 } := by
  rfl

end SharpLsp.WatcherRescan
