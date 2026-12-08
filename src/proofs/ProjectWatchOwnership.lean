/-!
Model of the project dependency ownership Signal. The watched paths are the
union of the current consumers' project sets. [VSCODE-REACTIVITY-WATCHERS-PROJECTS]
-/

namespace SharpLsp.ProjectWatchOwnership

set_option warningAsError true

def tracked {Path : Type} (owners : List (List Path)) (project : Path) : Prop :=
  ∃ paths ∈ owners, project ∈ paths

theorem replaceOneOwner {Path : Type} (remaining : List (List Path))
    (replacement : List Path) (project : Path) :
    tracked (replacement :: remaining) project ↔
      project ∈ replacement ∨ tracked remaining project := by
  constructor
  · rintro ⟨paths, owner, included⟩
    rcases List.mem_cons.mp owner with rfl | other
    · exact Or.inl included
    · exact Or.inr ⟨paths, other, included⟩
  · rintro (included | ⟨paths, owner, included⟩)
    · exact ⟨replacement, List.mem_cons_self, included⟩
    · exact ⟨paths, List.mem_cons_of_mem _ owner, included⟩

theorem emptyOwnerReleasesExactlyUnsharedProjects {Path : Type}
    (remaining : List (List Path)) (project : Path) :
    tracked ([] :: remaining) project ↔ tracked remaining project := by
  simpa using replaceOneOwner remaining [] project

/-- Snapshot identity is modeled as a fresh number on every full tree build. -/
def dependencyRefreshRuns (mounted loaded : Bool) (captured current : Nat) : Prop :=
  mounted = true ∧ loaded = true ∧ captured = current

theorem structuralRenderSupersedesDependencyRefresh (mounted loaded : Bool)
    (captured current : Nat) (changed : captured < current) :
    ¬ dependencyRefreshRuns mounted loaded captured current := by
  intro refresh
  exact (Nat.ne_of_lt changed) refresh.2.2

theorem dependencyEditRebuildsAnUnchangedMountedTree (snapshot : Nat) :
    dependencyRefreshRuns true true snapshot snapshot := by
  exact ⟨rfl, rfl, rfl⟩

end SharpLsp.ProjectWatchOwnership
