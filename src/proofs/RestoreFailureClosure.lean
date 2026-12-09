/-!
Model of the reverse-reference worklist in WorkspaceRestore.MarkBlocked.
Implements [DIAG-RESTORE] and [PERF-PROGRESSIVE-LOAD].
-/

namespace SharpLsp.RestoreFailureClosure

set_option warningAsError true

/-- `imports source dependent` is an edge in the reverse-reference graph. -/
inductive Blocked {Project : Type} (imports : Project → Project → Prop)
    (failed : Project → Prop) : Project → Prop where
  | restoreFailure {project} : failed project → Blocked imports failed project
  | dependencyFailure {source dependent} : Blocked imports failed source →
      imports source dependent → Blocked imports failed dependent

/-- One worklist item adds its dependents to the set of excluded projects. -/
def addDependents {Project : Type} (imports : Project → Project → Prop)
    (known : Project → Prop) (source : Project) : Project → Prop :=
  fun project => known project ∨ imports source project

theorem initialFailuresAreSound {Project : Type} (imports : Project → Project → Prop)
    (failed : Project → Prop) : ∀ project, failed project → Blocked imports failed project :=
  fun _ failure => .restoreFailure failure

/-- Visiting a queued failure cannot exclude a project outside the failed dependency cone. -/
theorem visitingPreservesSoundness {Project : Type} (imports : Project → Project → Prop)
    (failed known : Project → Prop) (source : Project)
    (ancestor : known source) (sound : ∀ project, known project → Blocked imports failed project) :
    ∀ project, addDependents imports known source project → Blocked imports failed project := by
  intro project added
  cases added with
  | inl previous => exact sound project previous
  | inr edge => exact .dependencyFailure (sound source ancestor) edge

/-- Once every queued failure is visited, all transitive dependents are excluded. -/
theorem closedWorklistIsComplete {Project : Type} (imports : Project → Project → Prop)
    (failed known : Project → Prop) (seeded : ∀ project, failed project → known project)
    (closed : ∀ source dependent, known source → imports source dependent → known dependent) :
    ∀ project, Blocked imports failed project → known project := by
  intro project blocked
  induction blocked with
  | restoreFailure failure => exact seeded _ failure
  | dependencyFailure _ edge parent => exact closed _ _ parent edge

/-- The SDK restore lock tracks shared workspace opens and one exclusive package edit. -/
structure RestoreAccess where
  workspaceReaders : Nat
  packageWriter : Bool

inductive RestoreStep : RestoreAccess → RestoreAccess → Prop where
  | workspaceStarts (readers : Nat) : RestoreStep ⟨readers, false⟩ ⟨readers + 1, false⟩
  | workspaceFinishes (readers : Nat) : RestoreStep ⟨readers + 1, false⟩ ⟨readers, false⟩
  | packageStarts : RestoreStep ⟨0, false⟩ ⟨0, true⟩
  | packageFinishes : RestoreStep ⟨0, true⟩ ⟨0, false⟩

inductive RestoreHistory : RestoreAccess → Prop where
  | empty : RestoreHistory ⟨0, false⟩
  | next {before after : RestoreAccess} :
      RestoreHistory before → RestoreStep before after → RestoreHistory after

/-- Stale workspace outputs cannot overwrite a package restore in any admitted schedule.
    [PKG-VULN-DIAG] -/
theorem packageRestoreHasExclusiveAccess (access : RestoreAccess)
    (history : RestoreHistory access) :
    access.packageWriter = true → access.workspaceReaders = 0 := by
  cases history with
  | empty => simp
  | next _ transition =>
    cases transition <;> simp

end SharpLsp.RestoreFailureClosure
