/-!
# What every verification system's results may claim

The rules `src/sharplsp/src/verifiers` and `verify_lifecycle.rs` ship, for every system
alike ([VERIFY-INVARIANTS-SOUNDNESS], [VERIFY-ADAPTERS-LEANTESTING],
[VERIFY-ADAPTERS-OSPREY], [VERIFY-ARCHITECTURE-LSP]):

1. a law about code is proved only when Lean proved it and the code still matches;
2. a promise is proved only when it was checked, and an unchecked one is never silent;
3. saves lose no file and check no file twice at once;
4. withdrawing Workspace Trust stands even when the settings beside it are rejected;
5. publishing only what changed shows the editor exactly the latest problems.

`printTables` prints a table for each rule. `docs/models/verifier-verdicts-conformance.json`
holds them, and Rust tests hold the shipped functions to every row: `report_tests.rs` of
LeanTesting (1), `report_tests.rs` and `promises_tests.rs` of Osprey (2),
`verify_rechecks_tests.rs` (3), `configuration_live_tests.rs` (4) and
`verify_host_tests/model.rs` (5).
-/

namespace VerifierVerdicts

/-- Why a result is unknown, as on the wire. -/
inductive Reason where
  | missingEvidence | hole | axiomDependency | outOfFuel | timeout | unsupported | toolError
  deriving DecidableEq, Repr

inductive Verdict where
  | proved
  | failed
  | unknown (reason : Reason)
  deriving DecidableEq, Repr

/-- What ties a law to the code it speaks about. -/
inductive Link where
  | none | broken | drifted | unchecked | current
  deriving DecidableEq, Repr

/-- `leantesting::report::law_verdict`. -/
def lawVerdict (kernel : Verdict) (link : Link) : Verdict :=
  match link, kernel with
  | .broken, _ => .failed
  | .drifted, .proved => .unknown .missingEvidence
  | .unchecked, .proved => .unknown .missingEvidence
  | _, kernel => kernel

/-- Green needs both halves: Lean's word, and code that is what the law was proved about. -/
theorem lawVerdict_proved_iff (kernel : Verdict) (link : Link) :
    lawVerdict kernel link = .proved ↔ kernel = .proved ∧ (link = .none ∨ link = .current) := by
  cases link <;> cases kernel <;> simp [lawVerdict]

/-- Nothing about the code turns a refused proof into anything better. -/
theorem lawVerdict_keeps_failure (link : Link) : lawVerdict .failed link = .failed := by
  cases link <;> rfl

/-- What the check established about one promise. -/
structure Facts where
  checked : Bool
  refuted : Bool
  passed : Bool

/-- `osprey::report::promise_verdict`. -/
def promiseVerdict (facts : Facts) : Verdict :=
  if facts.refuted then .failed
  else if !facts.checked then .unknown .unsupported
  else if facts.passed then .proved
  else .unknown .missingEvidence

/-- `osprey::report::ignored_promise`: the promises that get a warning of their own. -/
def warned (facts : Facts) : Bool := promiseVerdict facts == .unknown .unsupported

theorem promiseVerdict_proved_iff (facts : Facts) :
    promiseVerdict facts = .proved ↔
      facts.checked = true ∧ facts.passed = true ∧ facts.refuted = false := by
  obtain ⟨checked, refuted, passed⟩ := facts
  cases checked <;> cases refuted <;> cases passed <;> simp [promiseVerdict]

/-- A promise nobody checked is never green and never silent (osprey#781). -/
theorem unchecked_is_never_silent (facts : Facts) (h : facts.checked = false) :
    promiseVerdict facts ≠ .proved ∧ (promiseVerdict facts = .failed ∨ warned facts = true) := by
  obtain ⟨checked, refuted, passed⟩ := facts
  subst h
  cases refuted <;> cases passed <;> simp [promiseVerdict, warned]

/-- `osprey::promises::agreed`: `current` is the checker Osprey 0.51.2 and later read from a
file, `exact` the one earlier versions read. -/
def agreed {Name : Type} [DecidableEq Name] (current exact : Option Name) : Option Name :=
  if exact = current then current else none

/-- A checker is named only when whichever version is installed ran that one. -/
theorem agreed_is_what_ran {Name : Type} [DecidableEq Name] (current exact : Option Name)
    (name : Name) (h : agreed current exact = some name) :
    current = some name ∧ exact = some name := by
  unfold agreed at h
  split at h
  · next same => exact ⟨h, same.trans h⟩
  · cases h

/-- Nothing is lost when the versions agree. -/
theorem agreed_self {Name : Type} [DecidableEq Name] (named : Option Name) :
    agreed named named = named := by
  simp [agreed]

section Saves

variable {File : Type} [DecidableEq File]

/-- One running check holds the files it has not reached yet. -/
abbrev Batch (File : Type) := List File

/-- A save outdates every running check of one of its files. -/
def outdated (files batch : Batch File) : Bool := batch.any (· ∈ files)

/-- `Rechecks::start`: the outdated checks stop, and the new one takes their files over.
Rust compares later batches with the files taken over so far; batches are disjoint, so
only the save's own files can match, which `disjoint_ignores_taken` shows. -/
def start (running : List (Batch File)) (files : Batch File) : List (Batch File) :=
  running.filter (fun batch => !outdated files batch) ++
    [files ++ (running.filter (outdated files)).flatten]

/-- No file is in two running checks. -/
def Exclusive (running : List (Batch File)) : Prop :=
  running.Pairwise fun left right => ∀ file ∈ left, file ∉ right

theorem not_outdated {files batch : Batch File} (h : outdated files batch = false) :
    ∀ file ∈ batch, file ∉ files := by
  simpa [outdated] using h

/-- A batch disjoint from another stays so after a save takes the other over. -/
theorem disjoint_ignores_taken (files taken batch : Batch File)
    (apart : ∀ file ∈ taken, file ∉ batch) :
    outdated (files ++ taken) batch = outdated files batch := by
  rw [Bool.eq_iff_iff]
  simp only [outdated, List.any_eq_true, decide_eq_true_eq, List.mem_append]
  constructor
  · rintro ⟨file, inBatch, inFiles | inTaken⟩
    · exact ⟨file, inBatch, inFiles⟩
    · exact absurd inBatch (apart file inTaken)
  · rintro ⟨file, inBatch, inFiles⟩
    exact ⟨file, inBatch, .inl inFiles⟩

/-- Every file that was waiting, or was just saved, is waiting now, and no other is. -/
theorem start_loses_nothing (running : List (Batch File)) (files : Batch File) (file : File) :
    file ∈ (start running files).flatten ↔ file ∈ files ∨ file ∈ running.flatten := by
  simp only [start, List.flatten_append, List.mem_append, List.flatten_cons, List.flatten_nil,
    List.append_nil, List.mem_flatten, List.mem_filter]
  constructor
  · rintro (⟨batch, ⟨inRunning, _⟩, inBatch⟩ | inFiles | ⟨batch, ⟨inRunning, _⟩, inBatch⟩)
    · exact .inr ⟨batch, inRunning, inBatch⟩
    · exact .inl inFiles
    · exact .inr ⟨batch, inRunning, inBatch⟩
  · rintro (inFiles | ⟨batch, inRunning, inBatch⟩)
    · exact .inr (.inl inFiles)
    · cases h : outdated files batch
      · exact .inl ⟨batch, ⟨inRunning, by simp [h]⟩, inBatch⟩
      · exact .inr (.inr ⟨batch, ⟨inRunning, h⟩, inBatch⟩)

omit [DecidableEq File] in
/-- Two different running checks share no file, in whichever order they started. -/
theorem Exclusive.apart {running : List (Batch File)} (exclusive : Exclusive running)
    {left right : Batch File} (leftIn : left ∈ running) (rightIn : right ∈ running)
    (differ : left ≠ right) : ∀ file ∈ left, file ∉ right := by
  induction running with
  | nil => cases leftIn
  | cons head tail ih =>
    obtain ⟨fromHead, rest⟩ := List.pairwise_cons.mp exclusive
    rcases List.mem_cons.mp leftIn with rfl | leftTail <;>
      rcases List.mem_cons.mp rightIn with rfl | rightTail
    · exact absurd rfl differ
    · exact fromHead right rightTail
    · exact fun file inLeft inRight => fromHead left leftTail file inRight inLeft
    · exact ih rest leftTail rightTail

/-- However many saves arrive, each file is being checked at most once. -/
theorem start_exclusive (running : List (Batch File)) (files : Batch File)
    (before : Exclusive running) : Exclusive (start running files) := by
  unfold Exclusive start
  rw [List.pairwise_append]
  refine ⟨before.filter _, List.pairwise_singleton _ _, ?_⟩
  intro kept keptIn merged mergedIn file inKept
  obtain ⟨keptRunning, keptFresh⟩ := List.mem_filter.mp keptIn
  have fresh : outdated files kept = false := by simpa using keptFresh
  rw [List.mem_singleton.mp mergedIn, List.mem_append]
  rintro (inFiles | inTaken)
  · exact not_outdated fresh file inKept inFiles
  · obtain ⟨batch, batchIn, inBatch⟩ := List.mem_flatten.mp inTaken
    obtain ⟨batchRunning, batchOld⟩ := List.mem_filter.mp batchIn
    have differ : kept ≠ batch := by
      rintro rfl
      simp [fresh] at batchOld
    exact before.apart keptRunning batchRunning differ file inKept inBatch

end Saves

/-- What the engine runs under. -/
structure Applied (Config : Type) where
  config : Config
  trusted : Bool

/-- `configuration_live::settings_changed`: a rejected change keeps the previous settings,
but trust is not a setting. -/
def settingsChanged {Config : Type} (now : Applied Config) (trust : Option Bool)
    (accepted : Option Config) : Applied Config :=
  { config := accepted.getD now.config, trusted := trust.getD now.trusted }

/-- Withdrawn trust is withdrawn, whatever was wrong with the settings sent along. -/
theorem withdrawn_trust_stands {Config : Type} (now : Applied Config)
    (accepted : Option Config) : (settingsChanged now (some false) accepted).trusted = false := rfl

/-- A change that says nothing about trust grants none. -/
theorem trust_is_never_assumed {Config : Type} (now : Applied Config)
    (accepted : Option Config) (h : now.trusted = false) :
    (settingsChanged now none accepted).trusted = false := h

/-- `verify_lsp::problems_changed`. -/
def problemsChanged {Problems : Type} [DecidableEq Problems] (before now : Problems) : Bool :=
  before ≠ now

/-- `Events::on_state_changed`: send a file's problems only when they are new. -/
def push {File Problems : Type} [DecidableEq Problems] (before now shown : File → Problems) :
    File → Problems :=
  fun file => if problemsChanged (before file) (now file) then now file else shown file

/-- An editor that showed the last report shows this one, though unchanged files are not sent. -/
theorem push_shows_latest {File Problems : Type} [DecidableEq Problems]
    (before now shown : File → Problems) (synced : shown = before) :
    push before now shown = now := by
  funext file
  simp only [push, problemsChanged, synced]
  split <;> simp_all

def Reason.name : Reason → String
  | .missingEvidence => "MissingEvidence"
  | .hole => "Hole"
  | .axiomDependency => "AxiomDependency"
  | .outOfFuel => "OutOfFuel"
  | .timeout => "Timeout"
  | .unsupported => "Unsupported"
  | .toolError => "ToolError"

def Verdict.json : Verdict → String
  | .proved => "{\"kind\": \"Proved\"}"
  | .failed => "{\"kind\": \"Failed\"}"
  | .unknown reason => s!"\{\"kind\": \"Unknown\", \"reason\": \{\"kind\": \"{reason.name}\"}}"

def Link.name : Link → String
  | .none => "None"
  | .broken => "Broken"
  | .drifted => "Drifted"
  | .unchecked => "Unchecked"
  | .current => "Current"

def allReasons : List Reason :=
  [.missingEvidence, .hole, .axiomDependency, .outOfFuel, .timeout, .unsupported, .toolError]

def allVerdicts : List Verdict := .proved :: .failed :: allReasons.map .unknown

def allLinks : List Link := [.none, .broken, .drifted, .unchecked, .current]

theorem allVerdicts_complete (verdict : Verdict) : verdict ∈ allVerdicts := by
  cases verdict with
  | unknown reason => cases reason <;> decide
  | _ => decide

theorem allLinks_complete (link : Link) : link ∈ allLinks := by cases link <;> decide

def lawRows : List String :=
  allLinks.flatMap fun link => allVerdicts.map fun kernel =>
    s!"\{\"link\": \"{link.name}\", \"kernel\": {kernel.json}, \"verdict\": {(lawVerdict kernel link).json}}"

def promiseRows : List String :=
  [false, true].flatMap fun checked => [false, true].flatMap fun refuted =>
    [false, true].map fun passed =>
      let facts : Facts := { checked, refuted, passed }
      s!"\{\"checked\": {checked}, \"refuted\": {refuted}, \"passed\": {passed}, " ++
        s!"\"verdict\": {(promiseVerdict facts).json}, \"warned\": {warned facts}}"

def json {Item : Type} [ToString Item] : Option Item → String
  | some item => toString item
  | none => "null"

def jsonList (items : List String) : String := s!"[{", ".intercalate items}]"

/-- Everything `current` and `exact` can be to each other. -/
def agreedRows : List String :=
  let names := [none, some "\"bounded\"", some "\"dependent\""]
  names.flatMap fun current => names.map fun exact =>
    s!"\{\"current\": {json current}, \"exact\": {json exact}, \"agreed\": {json (agreed current exact)}}"

/-- Files saved together, over and over: apart, overlapping, and one inside another. -/
def saves : List (Batch Nat) := [[0], [1], [2], [0, 1], [1, 2]]

/-- The files of `batch`, each once and in order. -/
def filesOf (batch : Batch Nat) : String :=
  jsonList (((List.range 3).filter (· ∈ batch)).map toString)

/-- The running checks after three saves, when none finishes in between. -/
def saveRows : List String :=
  saves.flatMap fun first => saves.flatMap fun second => saves.map fun third =>
    let running := [first, second, third].foldl start []
    s!"\{\"saves\": {jsonList ([first, second, third].map filesOf)}, \"running\": {jsonList (running.map filesOf)}}"

/-- Every change of trust, sent with settings that are accepted and with ones that are not. -/
def trustRows : List String :=
  [false, true].flatMap fun trusted => [none, some true, some false].flatMap fun trust =>
    [none, some "new"].map fun accepted =>
      let after := settingsChanged { config := "old", trusted } trust accepted
      s!"\{\"trusted\": {trusted}, \"trust\": {json trust}, \"accepted\": {accepted.isSome}, " ++
        s!"\"after\": \{\"settings\": \"{after.config}\", \"trusted\": {after.trusted}}}"

/-- What an editor that showed a file's earlier problems shows after the next report. -/
def pushRows : List String :=
  let problems := ["", "a", "b", "ab"]
  problems.flatMap fun before => problems.map fun now =>
    let shown := push (fun () => before) (fun () => now) (fun () => before) ()
    s!"\{\"before\": \"{before}\", \"now\": \"{now}\", " ++
      s!"\"sent\": {problemsChanged before now}, \"shown\": \"{shown}\"}"

def table (name : String) (rows : List String) : String :=
  s!"  \"{name}\": [\n    " ++ ",\n    ".intercalate rows ++ "\n  ]"

/-- Print the tables (`make _proofs-lean`). -/
def printTables : IO Unit :=
  let tables := [table "laws" lawRows, table "promises" promiseRows, table "agreed" agreedRows,
    table "saves" saveRows, table "trust" trustRows, table "pushes" pushRows]
  IO.println ("{\n" ++ ",\n".intercalate tables ++ "\n}")

end VerifierVerdicts
