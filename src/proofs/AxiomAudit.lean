import Lean
import ActiveProjectLoadOrder
import BuildSettling
import EditorHandOver
import WriteQueue
import ExplorerReadAhead
import FSharpReaderCache
import FixAllBatching
import GeneratedTests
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
import «SharpLsp.Sidecar.Common»
import TestDiscoveryBackoff
import ToolInstall
import VerificationState
import VerifierVerdicts
import VerifyUiState
import WatcherRescan

/-!
Axiom audit for every model in `src/proofs`, and those kept beside a project
([VERIFY-PROOFS]).

`make _proofs-lean` builds the models with `lake build` (warnings are errors,
so a `sorry` fails) and then runs this file with `lake env lean`. It fails when

* a declaration of an imported model rests on an axiom other than Lean's
  standard three (`propext`, `Classical.choice`, `Quot.sound`) — an `axiom`
  declaration or a `sorryAx` dependency is never a proof, or
* a `.lean` file in one of these folders is not imported here, so no model escapes the
  audit by being added without it.
-/

open Lean Elab Command

/-- The axioms a classical Lean proof may use. -/
def standardAxioms : List Name := [``propext, ``Classical.choice, ``Quot.sound]

/-- Recursively collect `.lean` module names under `dir`, skipping `.lake` and `AxiomAudit.lean`. -/
partial def collectProofModules (dir : System.FilePath) (modPrefix : Name) : IO (List Name) := do
  let entries ← dir.readDir
  let mut acc : List Name := []
  for entry in entries.toList do
    if ← entry.path.isDir then
      if entry.fileName != ".lake" && entry.fileName != ".git" then
        let sub ← collectProofModules entry.path (modPrefix.str entry.fileName)
        acc := acc ++ sub
    else
      match entry.path.extension, entry.path.fileStem with
      | some "lean", some stem =>
        if !(modPrefix == .anonymous && stem == "AxiomAudit") then
          acc := acc ++ [modPrefix.str stem]
      | _, _ => pure ()
  return acc

/-- This folder, and the `proofs` folders of projects whose guarantees sit beside them. -/
def proofFolders : List System.FilePath :=
  [".", "../sidecars/SharpLsp.Sidecar.Common/proofs"]

/-- The module names of every `.lean` file in those folders, the audit excepted. -/
def proofModules : IO (List Name) :=
  proofFolders.flatMapM (collectProofModules · .anonymous)

/-- Every non-standard axiom under `name`, with `name`. -/
def foreignAxioms (name : Name) : CommandElabM (List (Name × Name)) := do
  let used ← liftCoreM (collectAxioms name)
  return used.toList.filter (!standardAxioms.contains ·) |>.map (name, ·)

elab "#audit_proof_axioms" : command => do
  let env ← getEnv
  let models ← proofModules
  if models.isEmpty then
    throwError "axiom audit found no .lean proof models in the working directory"
  let imported := env.header.moduleNames.toList
  for model in models do
    unless imported.contains model do
      throwError "{model}.lean is not imported by AxiomAudit.lean, so it is unaudited"
  let ours := fun (name : Name) =>
    (env.getModuleIdxFor? name).any fun idx => (env.header.moduleNames[idx.toNat]?).any models.contains
  let decls := env.constants.map₁.toList.map (·.1) |>.filter ours
  if decls.isEmpty then
    throwError "axiom audit found no declarations across {models.length} proof models"
  let foreign ← decls.flatMapM foreignAxioms
  unless foreign.isEmpty do
    throwError "proofs rest on non-standard axioms: {foreign}"
  logInfo m!"axiom audit: {decls.length} declarations in {models.length} models use only {standardAxioms}"

#audit_proof_axioms
