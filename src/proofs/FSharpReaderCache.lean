/-!
  Formal model of F# project-wide background reader queries vs exact queries
  ([SHARPLSP-ARCHITECTURE-PROJECTS-FSHARP-REFERENCES], GitHub #314).

  Proves:
  1. Once a reader's builder is warm and its own files are current, any number of
     unsaved edits to the declaring project never trigger a reader re-check on a
     background query (`canInvalidateProject = false`).
  2. An edit to the reader's own files DOES refresh the reader on the next
     background query and reflects the reader's new revision immediately.
  3. An exact query (rename, direct file check, monorepo dead code) always
     converges both the declaring-project reference revision and the reader's
     own revision so subsequent background queries observe the converged state.
-/

set_option warningAsError true

namespace SharpLsp.FSharpReaderCache

/-- State of one declaring project and one in-memory reader project. -/
structure ScopeState where
  declRev : Nat
  readerOwnRev : Nat
  builtDeclRev : Nat
  builtOwnRev : Nat
  readerBuilt : Bool
  deriving DecidableEq, Repr

/-- An unsaved edit to the declaring project advances `declRev` only. -/
def editDeclaring (s : ScopeState) : ScopeState :=
  { s with declRev := s.declRev + 1 }

/-- `k` consecutive unsaved edits to the declaring project. -/
def editDeclaringN : Nat → ScopeState → ScopeState
  | 0, s => s
  | k + 1, s => editDeclaring (editDeclaringN k s)

/-- An unsaved edit to the reader's own files advances `readerOwnRev`. -/
def editReader (s : ScopeState) : ScopeState :=
  { s with readerOwnRev := s.readerOwnRev + 1 }

/-- Whether a background reader query (`canInvalidateProject = false`) must
    type-check any file in the reader. -/
def backgroundNeedsReaderRecheck (s : ScopeState) : Bool :=
  !s.readerBuilt || decide (s.builtOwnRev ≠ s.readerOwnRev)

/-- State transition of `FindBackgroundReferencesInFile(..., canInvalidateProject = false)`:
    a cold reader builds once; a warm reader refreshes only when its own files changed. -/
def backgroundQuery (s : ScopeState) : ScopeState :=
  if !s.readerBuilt then
    { s with
      readerBuilt := true
      builtDeclRev := s.declRev
      builtOwnRev := s.readerOwnRev }
  else if s.builtOwnRev ≠ s.readerOwnRev then
    { s with builtOwnRev := s.readerOwnRev }
  else
    s

/-- Whether an exact query (`ParseAndCheckProject` / rename / file check) must
    re-check the reader. -/
def exactNeedsReaderRecheck (s : ScopeState) : Bool :=
  !s.readerBuilt || decide (s.builtOwnRev ≠ s.readerOwnRev) || decide (s.builtDeclRev ≠ s.declRev)

/-- State transition of an exact query (`checkAll`, rename, or checking a reader file). -/
def exactQuery (s : ScopeState) : ScopeState :=
  { s with
    readerBuilt := true
    builtDeclRev := s.declRev
    builtOwnRev := s.readerOwnRev }

/-- `editDeclaringN` preserves `readerBuilt`, `readerOwnRev`, and `builtOwnRev`. -/
theorem editDeclaringN_preserves_reader (k : Nat) (s : ScopeState) :
    (editDeclaringN k s).readerBuilt = s.readerBuilt ∧
    (editDeclaringN k s).readerOwnRev = s.readerOwnRev ∧
    (editDeclaringN k s).builtOwnRev = s.builtOwnRev := by
  induction k with
  | zero => exact ⟨rfl, rfl, rfl⟩
  | succ n ih =>
    simpa [editDeclaringN, editDeclaring] using ih

/-- A background query always warms a reader and leaves its own revision current. -/
theorem backgroundQuery_warms_and_syncs_own (s : ScopeState) :
    (backgroundQuery s).readerBuilt = true ∧
    (backgroundQuery s).builtOwnRev = s.readerOwnRev := by
  unfold backgroundQuery
  cases hBuilt : s.readerBuilt with
  | false => simp
  | true =>
    by_cases hOwn : s.builtOwnRev ≠ s.readerOwnRev
    · simp [hOwn]
    · have hEq : s.builtOwnRev = s.readerOwnRev := Classical.not_not.mp hOwn
      simp [hBuilt, hEq]

/-- Once warm and own-current, ANY number `k` of declaring-project edits never
    force a reader re-check on a background query (`canInvalidateProject = false`). -/
theorem declaringEdits_never_recheck_warm_reader
    (k : Nat) (s : ScopeState)
    (hBuilt : s.readerBuilt = true)
    (hOwn : s.builtOwnRev = s.readerOwnRev) :
    backgroundNeedsReaderRecheck (editDeclaringN k s) = false := by
  have ⟨hB, hR, hBO⟩ := editDeclaringN_preserves_reader k s
  unfold backgroundNeedsReaderRecheck
  rw [hB, hBuilt, hBO, hR, hOwn]
  simp

/-- A reader's own edit IS detected and reflected immediately by a background query. -/
theorem readerEdit_refreshes_on_backgroundQuery
    (s : ScopeState) (hOwn : s.builtOwnRev = s.readerOwnRev) :
    backgroundNeedsReaderRecheck (editReader s) = true ∧
    (backgroundQuery (editReader s)).builtOwnRev = (editReader s).readerOwnRev := by
  constructor
  · unfold backgroundNeedsReaderRecheck editReader
    have hNe : s.builtOwnRev ≠ s.readerOwnRev + 1 := by omega
    simp [hNe]
  · exact (backgroundQuery_warms_and_syncs_own (editReader s)).2

/-- An exact query (rename, file check, monorepo dead code) converges both revisions
    so neither exact nor background queries see stale state afterward. -/
theorem exactQuery_converges (s : ScopeState) :
    (exactQuery s).readerBuilt = true ∧
    (exactQuery s).builtDeclRev = (exactQuery s).declRev ∧
    (exactQuery s).builtOwnRev = (exactQuery s).readerOwnRev ∧
    exactNeedsReaderRecheck (exactQuery s) = false ∧
    backgroundNeedsReaderRecheck (exactQuery s) = false := by
  simp [exactQuery, exactNeedsReaderRecheck, backgroundNeedsReaderRecheck]

/-- A background query on a warm, own-current reader performs zero state transitions. -/
theorem backgroundQuery_idempotent_when_own_current
    (s : ScopeState)
    (hBuilt : s.readerBuilt = true)
    (hOwn : s.builtOwnRev = s.readerOwnRev) :
    backgroundQuery s = s := by
  simp [backgroundQuery, hBuilt, hOwn]

end SharpLsp.FSharpReaderCache
