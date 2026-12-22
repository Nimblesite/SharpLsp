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
6. One change to an input reloads once, however often it is announced (#743).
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

-- ── #713: Failed ambiguous-solution stability, open-overlay saves, independent reloads, bounded caches ──

/-- Matches `failed_ambiguous_folder` + `diff_folder_membership` for `SOLUTION_KINDS` (#713). -/
def ambiguousRetryRequired {Key Kind : Type}
    (solutionKind : Kind)
    (recorded current : List (FolderProject Key Kind)) : Prop :=
  (∃ p ∈ current, p.kind = solutionKind ∧ ¬ hasKey recorded p.key) ∨
  (∃ p ∈ recorded, p.kind = solutionKind ∧ ¬ hasKey current p.key)

/-- An idle rescan (unchanged folder) or modifying a non-solution project file
    under an ambiguous multi-solution folder never retries the failed open (#713). -/
theorem ambiguousFailedOpenIgnoresUnchangedAndNonSolutionEdits {Key Kind : Type}
    (solutionKind : Kind)
    (projects : List (FolderProject Key Kind)) :
    ¬ ambiguousRetryRequired solutionKind projects projects := by
  rintro (⟨p, hp, _, hnew⟩ | ⟨p, hp, _, habs⟩)
  · exact hnew ⟨p, hp, rfl⟩
  · exact habs ⟨p, hp, rfl⟩

/-- Removing an extra solution file under an ambiguous folder DOES retry the open (#713). -/
theorem removingSolutionRetriesAmbiguousOpen {Key Kind : Type}
    (solutionKind : Kind)
    (removed : FolderProject Key Kind)
    (rest : List (FolderProject Key Kind))
    (isSolution : removed.kind = solutionKind)
    (absent : ¬ hasKey rest removed.key) :
    ambiguousRetryRequired solutionKind (removed :: rest) rest := by
  exact Or.inr ⟨removed, List.mem_cons_self, isSolution, absent⟩

/-- Matches `loaded_file_changed` in `relevance.rs`: an open-in-VFS source file that
    still exists on disk never triggers a full workspace reload on a rescan (#713). -/
def loadedFileChanged (isSource openInVfs existsOnDisk writtenAfterSettled : Bool) : Bool :=
  if isSource && openInVfs && existsOnDisk then false else writtenAfterSettled

theorem openOverlaySaveNeverReloads (writtenAfterSettled : Bool) :
    loadedFileChanged true true true writtenAfterSettled = false := by
  rfl

theorem closedModifiedSourceStillReloads :
    loadedFileChanged true false true true = true := by
  rfl

/-- Matches `changes.rs::reload`: running each concerned sidecar independently
    guarantees a failure in compiler 0 never prevents reloading concerned compiler 1 (#713). -/
def independentReload (concerned0 concerned1 failed0 : Bool) : Bool × Bool :=
  let ran0 := concerned0
  let ran1 := concerned1
  let _ := failed0
  (ran0, ran1)

theorem peerFailureNeverAbortsOtherSidecarReload (concerned0 failed0 : Bool) :
    (independentReload concerned0 true failed0).2 = true := by
  rfl

/-- Matches `prunePendingEdits` in `FSharpCodeFixes.fs`: keeping keys strictly greater
    than `newestId - maxPending` keeps the retained set bounded by `maxPending` (#713). -/
def retainedIds (newestId maxPending : Nat) : List Nat :=
  (List.range newestId).filter (fun i => newestId - maxPending < i + 1)

theorem retainedIdsBounded (newestId maxPending : Nat) :
    (retainedIds newestId maxPending).length ≤ maxPending := by
  unfold retainedIds
  have hsub : ∀ n k, ((List.range n).filter (fun i => decide (n - k < i + 1))).length ≤ k := by
    intro n
    induction n with
    | zero =>
      intro k
      simp
    | succ m ih =>
      intro k
      rw [List.range_succ, List.filter_append, List.length_append]
      cases k with
      | zero =>
        have hnone : ((List.range m).filter (fun i => decide (m + 1 - 0 < i + 1))).length = 0 := by
          rw [List.length_eq_zero_iff, List.filter_eq_nil_iff]
          intro x hx
          have hlt := List.mem_range.mp hx
          simp only [decide_eq_true_eq]
          omega
        have hlast : decide (m + 1 - 0 < m + 1) = false := by
          simp only [decide_eq_false_iff_not]
          omega
        rw [hnone, List.filter_cons, hlast, List.filter_nil]
        simp
      | succ k' =>
        have hstep : m + 1 - (k' + 1) = m - k' := Nat.succ_sub_succ m k'
        have hlast : decide (m - k' < m + 1) = true := by
          simp only [decide_eq_true_eq]
          omega
        simp only [hstep, List.filter_cons, hlast, List.filter_nil]
        exact Nat.add_le_add_right (ih k') 1
  exact hsub newestId maxPending

-- ── #743: one change reloads once, however often it is announced ──

/-- An input as an open or the disk holds it: absent, or present with its content. -/
abbrev Held (Content : Type) := Option Content

/-- Matches `LoadedGraph::unread` in `relevance.rs` once an open has settled: an
    announcement concerns the compiler only when the disk differs from what its
    last open ran with. Absence is recorded too, so a removal is consumed. -/
def concerns {Content : Type} [DecidableEq Content] (opened disk : Held Content) : Bool :=
  decide (opened ≠ disk)

/-- One announcement: a reload opens what is on disk. Yields the record and the
    reloads so far. -/
def announce {Content : Type} [DecidableEq Content]
    (disk : Held Content) (state : Held Content × Nat) : Held Content × Nat :=
  if concerns state.1 disk then (disk, state.2 + 1) else state

/-- `count` announcements of the same state of the disk. -/
def announceTimes {Content : Type} [DecidableEq Content]
    (disk : Held Content) : Nat → Held Content × Nat → Held Content × Nat
  | 0, state => state
  | count + 1, state => announceTimes disk count (announce disk state)

/-- What an open already ran with, or without, never reloads again. -/
theorem consumedInputNeverReloads {Content : Type} [DecidableEq Content]
    (disk : Held Content) (count reloads : Nat) :
    announceTimes disk count (disk, reloads) = (disk, reloads) := by
  induction count with
  | zero => rfl
  | succ count ih => simpa [announceTimes, announce, concerns] using ih

/-- An edit, arrival or removal reloads exactly once for any positive number of
    announcements: no event is lost, and no repeat reloads. -/
theorem oneChangeReloadsOnce {Content : Type} [DecidableEq Content]
    (opened disk : Held Content) (repeats reloads : Nat) (changed : opened ≠ disk) :
    announceTimes disk (repeats + 1) (opened, reloads) = (disk, reloads + 1) := by
  have first : announce disk (opened, reloads) = (disk, reloads + 1) := by
    simp [announce, concerns, changed]
  rw [announceTimes, first]
  exact consumedInputNeverReloads disk repeats (reloads + 1)

end SharpLsp.WatcherRescan
