import Lean
import ActiveProjectLoadOrder
import ExplorerReadAhead
import FSharpReaderCache
import FixAllBatching
import HeapBufferWalk
import LoadProgressOrdering
import LoggingModes
import MemoryBounds
import ProcessGroupOwnership
import ProgressiveExplorer
import ProjectWatchOwnership
import RestoreFailureClosure
import SidecarProtocol
import SolutionSelection
import TestDiscoveryBackoff
import VerificationState
import WatcherRescan

/-!
Axiom audit for every model in `src/proofs` ([VERIFY-PROOFS]).

`make _proofs-lean` builds the models with `lake build` (warnings are errors,
so a `sorry` fails) and then runs this file with `lake env lean`. It fails when

* a declaration of an imported model rests on an axiom other than Lean's
  standard three (`propext`, `Classical.choice`, `Quot.sound`) — an `axiom`
  declaration or a `sorryAx` dependency is never a proof, or
* a `.lean` file in this folder is not imported here, so no model escapes the
  audit by being added without it.
-/

open Lean Elab Command

/-- The axioms a classical Lean proof may use. -/
def standardAxioms : List Name := [``propext, ``Classical.choice, ``Quot.sound]

/-- The module names of the `.lean` files beside this audit, the audit excepted. -/
def proofModules : IO (List Name) := do
  let entries ← System.FilePath.readDir "."
  return entries.toList.filterMap fun entry =>
    match entry.path.extension, entry.path.fileStem with
    | some "lean", some stem => if stem == "AxiomAudit" then none else some (Name.mkSimple stem)
    | _, _ => none

/-- Every non-standard axiom under `name`, with `name`. -/
def foreignAxioms (name : Name) : CommandElabM (List (Name × Name)) := do
  let used ← liftCoreM (collectAxioms name)
  return used.toList.filter (!standardAxioms.contains ·) |>.map (name, ·)

elab "#audit_proof_axioms" : command => do
  let env ← getEnv
  let models ← proofModules
  let imported := env.header.moduleNames.toList
  for model in models do
    unless imported.contains model do
      throwError "src/proofs/{model}.lean is not imported by AxiomAudit.lean, so it is unaudited"
  let ours := fun (name : Name) =>
    (env.getModuleIdxFor? name).any fun idx => (env.header.moduleNames[idx.toNat]?).any models.contains
  let decls := env.constants.map₁.toList.map (·.1) |>.filter ours
  let foreign ← decls.flatMapM foreignAxioms
  unless foreign.isEmpty do
    throwError "proofs rest on non-standard axioms: {foreign}"
  logInfo m!"axiom audit: {decls.length} declarations in {models.length} models use only {standardAxioms}"

#audit_proof_axioms
