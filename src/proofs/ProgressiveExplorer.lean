/-!
Formal verification of Solution Explorer progressive loading, lazy per-project
cache isolation, reveal isolation, edit-during-loading supersession, terminal
fetch-failure settlement, and removed-project pruning (pi13 #1, #3, #4, #5, #8, #9).
Implements [PERF-PROGRESSIVE-LOAD], [PERF-PROGRESSIVE-LOAD-PROOFS],
[SE-LOADING-FEEDBACK], and [VSCODE-REACTIVITY-STATE].
-/

namespace SharpLsp.ProgressiveExplorer

set_option warningAsError true

/-- Theorem 1 (pi13 #1): Incremental progressive insertion appends only keys not
    already rendered, preserving every existing project node identity. -/
def insertMissing {K : Type} [DecidableEq K] (existing : List K) (batch : List K) : List K :=
  batch.foldl (fun acc k => if k ∈ acc then acc else acc ++ [k]) existing

theorem foldl_append_preserves_prefix {K : Type} [DecidableEq K]
    (acc : List K) (batch : List K) :
    ∃ suffix, insertMissing acc batch = acc ++ suffix := by
  induction batch generalizing acc with
  | nil =>
      exact ⟨[], by simp [insertMissing]⟩
  | cons head tail ih =>
      simp only [insertMissing, List.foldl_cons]
      split
      · exact ih acc
      · rcases ih (acc ++ [head]) with ⟨rest, hRest⟩
        exact ⟨head :: rest, by simpa [insertMissing, List.append_assoc] using hRest⟩

theorem incremental_batch_preserves_existing_nodes {K : Type} [DecidableEq K]
    (existing batch : List K) (k : K) (hMem : k ∈ existing) :
    k ∈ insertMissing existing batch := by
  rcases foldl_append_preserves_prefix existing batch with ⟨suffix, hEq⟩
  rw [hEq]
  exact List.mem_append_left suffix hMem

/-- Theorem 2 (pi13 #4): Targeted in-place lazy symbol update modifies ONLY the
    target key `k`, leaving every other project's cached entry untouched. -/
def updateEntry {K V : Type} [DecidableEq K] (m : K → Option V) (k : K) (v : V) : K → Option V :=
  fun q => if q = k then some v else m q

theorem lazy_update_preserves_other_projects {K V : Type} [DecidableEq K]
    (m : K → Option V) (k other : K) (v : V) (hNe : other ≠ k) :
    updateEntry m k v other = m other := by
  simp [updateEntry, hNe]

/-- Theorem 3 (pi13 #5): When a document edit arrives while a project is loading
    under token `t1` and issues a superseding refresh token `t2` (`t1 < t2`), the
    late pre-edit reply `t1` is rejected while the post-edit reply `t2` is accepted. -/
structure LoadSlot where
  nextToken : Nat
  activeToken : Option Nat
  deriving Repr, DecidableEq

def startRequest (s : LoadSlot) : LoadSlot × Nat :=
  ({ nextToken := s.nextToken + 1, activeToken := some s.nextToken }, s.nextToken)

def acceptsReply (s : LoadSlot) (replyToken : Nat) : Prop :=
  s.activeToken = some replyToken

theorem edit_while_loading_supersedes_stale_reply (s : LoadSlot) :
    let (s1, t1) := startRequest s
    let (s2, t2) := startRequest s1
    ¬ acceptsReply s2 t1 ∧ acceptsReply s2 t2 := by
  simp [startRequest, acceptsReply]

/-- Theorem 4 (pi13 #3): Icon-only progress updates never bump `revealTick` and
    never trigger a full tree rebuild. -/
structure ExplorerTicks where
  structureBuilds : Nat
  revealTick : Nat
  iconUpdates : Nat
  deriving Repr, DecidableEq

inductive ExplorerEvent where
  | structureRebuild
  | projectSymbolsLoaded
  | iconOnlyProgress

def stepTicks (t : ExplorerTicks) : ExplorerEvent → ExplorerTicks
  | .structureRebuild =>
      { t with structureBuilds := t.structureBuilds + 1, revealTick := t.revealTick + 1 }
  | .projectSymbolsLoaded =>
      { t with revealTick := t.revealTick + 1 }
  | .iconOnlyProgress =>
      { t with iconUpdates := t.iconUpdates + 1 }

theorem icon_only_progress_never_wakes_reveal (t : ExplorerTicks) :
    (stepTicks t .iconOnlyProgress).revealTick = t.revealTick ∧
    (stepTicks t .iconOnlyProgress).structureBuilds = t.structureBuilds := by
  simp [stepTicks]

/-- Theorem 5 (pi13 #8): On terminal `workspaceSymbols` fetch failure when no
    sidecar progress is active, pending languages clear to empty so progress
    indicators and loading hover never remain wedged. -/
def reconcilePendingOnFailure {L : Type} (pending : List L) (progressActive : Bool) : List L :=
  if progressActive then pending else []

theorem terminal_fetch_failure_settles_idle_pending {L : Type} (pending : List L) :
    reconcilePendingOnFailure pending false = [] := by
  simp [reconcilePendingOnFailure]

theorem active_progress_preserved_on_fetch_failure {L : Type} (pending : List L) :
    reconcilePendingOnFailure pending true = pending := by
  simp [reconcilePendingOnFailure]

/-- Theorem 6 (pi13 #9): Pruning `loadProgress.projects` against the accepted
    workspace project set retains only projects present in that response. -/
def pruneProgress {K : Type} [DecidableEq K] (stored valid : List K) : List K :=
  stored.filter (fun k => decide (k ∈ valid))

theorem prune_bounds_progress_projects {K : Type} [DecidableEq K]
    (stored valid : List K) (k : K) (hMem : k ∈ pruneProgress stored valid) :
    k ∈ valid := by
  have hDec : decide (k ∈ valid) = true := (List.mem_filter.mp hMem).2
  exact of_decide_eq_true hDec

/-- Each native bar has a fresh reporter identity and its own percent. -/
structure NativeBar where
  token : Nat
  percent : Nat

def replaceBar (old : NativeBar) : NativeBar :=
  ⟨old.token + 1, 0⟩

def updateBar (bar : NativeBar) (token percent : Nat) : NativeBar :=
  if token = bar.token then { bar with percent := max bar.percent percent } else bar

theorem switchingResetsPercentAndRetiresThePreviousReporter (old : NativeBar) (percent : Nat) :
    (replaceBar old).percent = 0 ∧
    updateBar (replaceBar old) old.token percent = replaceBar old := by
  simp [replaceBar, updateBar]

theorem updatesAreMonotonicWithinOneBar (bar : NativeBar) (percent : Nat) :
    bar.percent ≤ (updateBar bar bar.token percent).percent := by
  simpa [updateBar] using Nat.le_max_left bar.percent percent

/-- What a derivation asks VS Code to repaint (#743). -/
inductive Repaint (Row : Type) where
  | whole
  | rows (changed : List Row)
  deriving Repr, DecidableEq

/-- A signal written twice in one batch reaches its readers once, with the last value. -/
def sharedSignal {Row : Type} (writes : List (Repaint Row)) : List (Repaint Row) :=
  writes.getLast?.toList

/-- One signal per writer, as `explorerTree`, `explorerProgressRows` and
    `explorerSymbolRows` are: each delivers its own last write. -/
def ownedSignals {Row : Type} (tree progress symbols : Option (Repaint Row)) :
    List (Repaint Row) :=
  tree.toList ++ progress.toList ++ symbols.toList

/-- The defect: a rebuild and a row change in one batch, through one signal, lose the
    rebuild, so VS Code keeps rows nothing repaints again. -/
theorem sharedSignalLosesTheRebuild {Row : Type} (changed : List Row) :
    Repaint.whole ∉ sharedSignal [.whole, .rows changed] := by
  simp [sharedSignal]

/-- With one writer per signal every write of a batch is delivered. -/
theorem ownedSignalsDeliverEveryWrite {Row : Type}
    (tree progress symbols : Option (Repaint Row)) (write : Repaint Row)
    (written : tree = some write ∨ progress = some write ∨ symbols = some write) :
    write ∈ ownedSignals tree progress symbols := by
  rcases written with h | h | h <;> simp [ownedSignals, h]

/-- So a rebuild always repaints the whole tree, whatever else its batch changed. -/
theorem rebuildAlwaysRepaintsWhole {Row : Type} (progress symbols : Option (Repaint Row)) :
    Repaint.whole ∈ ownedSignals (some .whole) progress symbols :=
  ownedSignalsDeliverEveryWrite _ _ _ _ (Or.inl rfl)

end SharpLsp.ProgressiveExplorer
