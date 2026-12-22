/-!
# Where generated C# tests may go

The rules `src/sharplsp/src/verifiers/generated_tests.rs` ships
([VERIFY-UI-GENERATE-TESTS], #742). An SDK project compiles every `.cs` file beneath its
folder, so a file of xUnit tests breaks each project above it that has no xUnit.

1. wherever tests are written, every project that compiles them has xUnit;
2. they stay beside the proof whenever that is safe;
3. a destination the user chose is used or refused, never replaced;
4. they are refused only when no project can hold them.

`printTables` prints what happens in every small workspace.
`docs/models/generated-tests-conformance.json` holds it, and a Rust test builds each
workspace on disk and checks the shipped function against its row.
-/

namespace GeneratedTests

/-- A folder, as its names from the workspace down. -/
abbrev Folder := List String

/-- A C# project: where it lies, whether it has xUnit, and the folders of the projects it
references. -/
structure Project where
  folder : Folder
  xunit : Bool
  references : List Folder

/-- An SDK project compiles what lies beneath its folder. -/
def compiles (project : Project) (folder : Folder) : Bool := project.folder.isPrefixOf folder

/-- `broken_by`: the first project a test file in `folder` would break. -/
def brokenBy (projects : List Project) (folder : Folder) : Option Project :=
  projects.find? fun project => compiles project folder && !project.xunit

/-- Whether `test_folder` may answer the folder of `project` for the tests of `library`. -/
def holds (projects : List Project) (library project : Project) : Bool :=
  project.xunit && project.references.contains library.folder &&
    (brokenBy projects project.folder).isNone

/-- `place`: the folder the tests go to, or `none` when they are refused. -/
def place (projects : List Project) (wanted : Folder) (chosen : Bool) : Option Folder :=
  match brokenBy projects wanted with
  | none => some wanted
  | some library =>
    if chosen then none
    else (projects.find? (holds projects library)).map (·.folder)

/-- A folder that breaks nothing is compiled only by projects that have xUnit. -/
theorem unbroken_is_safe (projects : List Project) (folder : Folder)
    (unbroken : brokenBy projects folder = none) (project : Project)
    (exists_ : project ∈ projects) (compiled : compiles project folder = true) :
    project.xunit = true := by
  have none_breaks := List.find?_eq_none.mp unbroken project exists_
  simpa [compiled] using none_breaks

/-- The defect of #742 cannot happen: whatever project compiles the generated tests has
xUnit, so what built before still finds every type it names. -/
theorem never_breaks_a_project (projects : List Project) (wanted placed : Folder)
    (chosen : Bool) (written : place projects wanted chosen = some placed)
    (project : Project) (exists_ : project ∈ projects)
    (compiled : compiles project placed = true) : project.xunit = true := by
  refine unbroken_is_safe projects placed ?_ project exists_ compiled
  unfold place at written
  split at written
  · next unbroken => simpa [← Option.some.inj written] using unbroken
  · next library _ =>
    split at written
    · simp at written
    · obtain ⟨home, found, rfl⟩ := Option.map_eq_some_iff.mp written
      have held := List.find?_some found
      simp only [holds, Bool.and_eq_true, Option.isNone_iff_eq_none] at held
      exact held.2

/-- Tests stay beside the proof whenever nothing there breaks. -/
theorem stays_where_it_is_safe (projects : List Project) (wanted : Folder) (chosen : Bool)
    (unbroken : brokenBy projects wanted = none) :
    place projects wanted chosen = some wanted := by
  simp [place, unbroken]

/-- A destination the user chose is used as it is or refused. -/
theorem chosen_is_never_replaced (projects : List Project) (wanted placed : Folder)
    (written : place projects wanted true = some placed) : placed = wanted := by
  unfold place at written
  split at written
  · exact (Option.some.inj written).symm
  · simp at written

/-- A refusal is never needless: something would break, and no project can hold the tests. -/
theorem refused_only_without_a_home (projects : List Project) (wanted : Folder)
    (refused : place projects wanted false = none) :
    ∃ library, brokenBy projects wanted = some library ∧
      ∀ project ∈ projects, holds projects library project = false := by
  unfold place at refused
  split at refused
  · simp at refused
  · next library broken =>
    refine ⟨library, broken, fun project exists_ => ?_⟩
    simp only [Bool.false_eq_true, if_false, Option.map_eq_none_iff] at refused
    simpa using List.find?_eq_none.mp refused project exists_

/-- The workspace of one row: a library with a proof, and a second project beside it or
inside it. -/
def workspace (library tests references nested : Bool) : List Project :=
  [{ folder := ["Orders"], xunit := library, references := [] },
   { folder := if nested then ["Orders", "Tests"] else ["Orders.Tests"], xunit := tests,
     references := if references then [["Orders"]] else [] }]

/-- One row of the table. -/
def row (library tests references nested chosen : Bool) : String :=
  let placed := place (workspace library tests references nested) ["Orders", "proofs"] chosen
  let placed := placed.elim "null" fun folder => s!"\"{"/".intercalate folder}\""
  s!"\{\"library_xunit\": {library}, \"tests_xunit\": {tests}, \"references\": {references}, " ++
    s!"\"nested\": {nested}, \"chosen\": {chosen}, \"placed\": {placed}}"

/-- Print the table (`make _proofs-lean`). -/
def printTables : IO Unit :=
  let either := [false, true]
  let rows := either.flatMap fun library => either.flatMap fun tests =>
    either.flatMap fun references => either.flatMap fun nested =>
      either.map fun chosen => row library tests references nested chosen
  IO.println ("[\n  " ++ ",\n  ".intercalate rows ++ "\n]")

end GeneratedTests
