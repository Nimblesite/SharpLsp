/- [PROOF-GUARD] Asks Lean what each theorem rests on and what it is about. No source text is searched: everything here is
read from the compiled modules. `proof-guard.sh --audit` runs it with the manifest's lines as jobs, `kind:Module:Module,…`:

  proves:Proofs:Shipped,…     every theorem in Proofs is about the shipped modules it imports
  replays:Model:              every theorem in Model is about what `printTables` (or `main`) prints, the table a test replays,
                              and speaks of no function that the table never runs
  covers:Shipped:Proofs,…     every definition in Shipped is named in a theorem of the proof modules
  tool:Module:                Module declares no theorem

1. SOUND. Lean's kernel checks every declaration again from nothing, and each may rest only on Lean's own three axioms. So
   `sorry`, `admit`, `axiom`, `native_decide`, `decide +native`, `bv_decide` and a skipped kernel check all fail, by name.
2. ABOUT THE CODE. A theorem's statement must lead to the shipped code, through the module's own definitions if need be.
   A theorem about a copy of the code does not count, even beside a real import.
3. SAYS SOMETHING. The bodies of the shipped code are taken away and each theorem is checked again. One that still holds
   (`True`, `f x = f x`, anything true of every function of that type) says nothing about the code.
A theorem that fails 2 or 3 is allowed only as a lemma in the proof of one that passes both. -/
import Lean
open Lean Meta Elab

namespace ProofGuard

def trusted : List Name := [``propext, ``Quot.sound, ``Classical.choice]

def options : Options := maxRecDepth.set (maxHeartbeats.set {} 0) 1000000

def core (env : Environment) (action : CoreM α) (heartbeats : Nat := 0) : IO α := do
  let (found, _) ← action.toIO { fileName := "<audit>", fileMap := default, options, maxHeartbeats := heartbeats } { env }
  return found

def shown (name : Name) : Name := privateToUserName name

/-- The constants each of `modules` holds. -/
def constants (env : Environment) (modules : List Name) : List ConstantInfo :=
  modules.filterMap (env.getModuleIdx? ·) |>.filterMap (env.header.moduleData[·.toNat]?) |>.flatMap (·.constants.toList)

/-- Written by a person: Lean records where it was written, which it does not for the lemmas it generates. -/
def written (env : Environment) (info : ConstantInfo) : Bool :=
  !(shown info.name).isInternalDetail && !isReservedName env info.name && (declRangeExt.find? env info.name).isSome

/-- Parts of a data type rather than behaviour: recursors, projections and matchers. -/
def structural (env : Environment) (name : Name) : Bool :=
  isAuxRecursor env name || isNoConfusion env name || env.isProjectionFn name || Meta.isMatcherCore env name

def isPredicate : Expr → Bool
  | .forallE _ _ body _ => isPredicate body
  | .sort level => level.isZero
  | _ => false

/-! ## The kernel, from nothing -/

/-- What stays of a declaration when the environment is rebuilt. -/
inductive Keep where
  | whole | typeOnly | nothing

structure Rebuilt where
  kernel : Kernel.Environment
  /-- Each declaration tried, with the reason it did not go in. -/
  tried : NameMap (Option String) := {}

abbrev Rebuild := StateT Rebuilt IO

def try! (names : List Name) (declaration : Declaration) : Rebuild Bool := do
  let state ← get
  match state.kernel.addDecl options declaration with
  | .ok kernel =>
    set { state with kernel, tried := names.foldl (fun tried name => tried.insert name none) state.tried }
    return true
  | .error refusal =>
    let why ← (refusal.toMessageData options).toString
    let why := why.takeWhile (· != '\n') |> toString
    modify fun state => { state with tried := names.foldl (fun tried name => tried.insert name (some why)) state.tried }
    return false

/-- Puts `name` in, after everything it uses. True when the kernel took it. -/
partial def rebuild (own : NameMap ConstantInfo) (keep : ConstantInfo → Keep) (name : Name) : Rebuild Bool := do
  let some info := own.find? name | return true
  if let some answer := (← get).tried.find? name then return answer.isNone
  let refuse (names : List Name) (why : String) : Rebuild Bool := do
    modify fun state => { state with tried := names.foldl (fun tried name => tried.insert name (some why)) state.tried }
    return false
  let uses (names : List Name) (used : List Name) : Rebuild Bool := do
    for one in used do
      if !names.contains one then
        unless ← rebuild own keep one do return ← refuse names s!"it uses {shown one}"
    return true
  match info with
  | .ctorInfo held => rebuild own keep held.induct
  | .recInfo held => rebuild own keep (held.all.headD .anonymous)
  | .quotInfo _ => return true
  | .inductInfo held =>
    let types := held.all.filterMap own.find?
    let builds := types.flatMap fun type => (type.inductiveVal!.ctors.filterMap own.find?)
    let recursors := own.toList.map (·.2) |>.filter fun one => one matches .recInfo _ && (one.name.getPrefix == held.name || held.all.contains one.name.getPrefix)
    let names := (types ++ builds ++ recursors).map (·.name)
    if keep info matches .nothing then return ← refuse names "its definition is taken away"
    unless ← uses names ((types ++ builds).flatMap (·.type.getUsedConstants.toList)) do return false
    let shapes := types.map fun type =>
      { name := type.name, type := type.type,
        ctors := type.inductiveVal!.ctors.filterMap own.find? |>.map fun build => { name := build.name, type := build.type } }
    try! names (.inductDecl held.levelParams held.numParams shapes false)
  | _ =>
    if info.isUnsafe || info.isPartial then return ← refuse [name] "it is unsafe or partial"
    match keep info with
    | .nothing => refuse [name] "its definition is taken away"
    | .typeOnly =>
      unless ← uses [name] info.type.getUsedConstants.toList do return false
      try! [name] (.axiomDecl { name, levelParams := info.levelParams, type := info.type, isUnsafe := false })
    | .whole =>
      unless ← uses [name] info.getUsedConstantsAsSet.toList do return false
      match info with
      | .axiomInfo held => try! [name] (.axiomDecl held)
      | .defnInfo held => try! [name] (.defnDecl held)
      | .thmInfo held => try! [name] (.thmDecl held)
      | .opaqueInfo held => try! [name] (.opaqueDecl held)
      | _ => return false

/-- `own`, put into an environment that holds only the libraries. -/
def rebuildAll (libraries : Environment) (own : List ConstantInfo) (keep : ConstantInfo → Keep) : IO Rebuilt := do
  let held := own.foldl (fun held info => held.insert info.name info) ({} : NameMap ConstantInfo)
  let (_, state) ← (own.forM fun info => discard <| rebuild held keep info.name).run { kernel := libraries.toKernelEnv }
  return state

/-! ## What a theorem is about -/

/-- `names` and everything `within` that their types and bodies lead to. -/
partial def reach (env : Environment) (within : Name → Bool) (proofs : Bool) (seen : NameSet) : List Name → NameSet
  | [] => seen
  | name :: next =>
    if seen.contains name || !within name then reach env within proofs seen next
    else match env.find? name with
      | some (.thmInfo held) =>
        reach env within proofs (seen.insert name) (held.type.getUsedConstants.toList ++ (if proofs then held.value.getUsedConstants.toList else []) ++ next)
      | some (.inductInfo held) => reach env within proofs (seen.insert name) (held.type.getUsedConstants.toList ++ held.ctors ++ next)
      | some held => reach env within proofs (seen.insert name) (held.getUsedConstantsAsSet.toList ++ next)
      | none => reach env within proofs seen next

/-- `anchors`, grown by every definition that a theorem about an anchor also speaks of. A model may print `allowed`, state
its laws about `Enabled`, and prove that the two agree: that theorem ties `Enabled` to the table. -/
partial def grown (speaksOf : List (List Name)) (anchors : NameSet) : NameSet :=
  let tied := speaksOf.filter (·.any anchors.contains) |>.flatten |>.filter (!anchors.contains ·)
  if tied.isEmpty then anchors else grown speaksOf (tied.foldl (·.insert ·) anchors)

/-- `type` with every constant of `gone` turned into a variable, so that a proof of it holds whatever they do. -/
partial def generalized (gone : Name → Bool) (type : Expr) (action : Expr → MetaM α) : MetaM α := do
  let some code := type.find? fun part => part.isConst && gone part.constName! | action type
  let kind ← pure ((← getConstInfo code.constName!).instantiateTypeLevelParams code.constLevels!)
  if (kind.find? fun part => part.isConst && gone part.constName!).isSome then throwError "its type speaks of the code"
  withLocalDeclD `code kind fun any => generalized gone (type.replace fun part => if part == code then some any else none) action

/-- Whether Lean's own automation proves `type` of any code at all. `helpers` are definitions to look through first. -/
def automatic (env : Environment) (gone helpers : Name → Bool) (type : Expr) : IO Bool := do
  let attempt : MetaM Bool := do
    generalized gone (← deltaExpand type helpers) fun type => do
      let goal ← mkFreshExprMVar type
      let (_, inner) ← goal.mvarId!.intros
      let (left, _) ← runTactic inner (← `(tactic| first | rfl | trivial | omega | simp_all))
      let proof ← instantiateMVars goal
      return left.isEmpty && !proof.hasSorry && !proof.hasExprMVar
  try core env (attempt.run') (heartbeats := 20000 * 1000) catch _ => return false

/-! ## The jobs -/

structure Answer where
  faults : List String := []
  notes : List String := []

/-- `tactics` loads the tables that Lean's tactics read, which take most of the memory. Lean turns them off after each import. -/
def load (modules : List Name) (tactics := false) : IO Environment := do
  if tactics then unsafe enableInitializersExecution
  importModules (modules.map fun module => { module }).toArray options (loadExts := tactics)

def axiomFaults (env : Environment) (module : Name) (infos : List ConstantInfo) : IO (List String) := do
  let mut faults := []
  for info in infos do
    let own := (← core env (collectAxioms info.name)).toList.filter (!trusted.contains ·)
    unless own.isEmpty || !written env info do
      faults := faults ++ [s!"{module}: {shown info.name} rests on {own.map shown}, not only on Lean's own axioms"]
  return faults

def proves (module : Name) (shipped : List Name) (replays : Bool) : IO Answer := do
  let env ← load [module] (tactics := true)
  let absent := shipped.filter (env.getModuleIdx? · |>.isNone)
  unless absent.isEmpty do return { faults := [s!"{module} does not import {absent}: a proof about a copy of the code is not a proof of the code"] }
  let mine := constants env [module]
  let code := constants env shipped
  let own := mine ++ code
  let faults ← axiomFaults env module own
  let libraries ← load (env.header.moduleNames.toList.filter fun name => !(module :: shipped).contains name)
  let again ← rebuildAll libraries own fun _ => .whole
  let refused := own.filterMap fun info => do
    let some why ← again.tried.find? info.name | none
    if info.isUnsafe || info.isPartial || !(info matches .thmInfo _ | .defnInfo _) then none
    else if why.startsWith "it uses" || why.startsWith "it is" then none
    else some s!"{module}: Lean's kernel refuses {shown info.name}: {why}"
  let theorems := mine.filter fun info => info matches .thmInfo _ && written env info
  if theorems.isEmpty then return { faults := faults ++ refused ++ [s!"{module} proves nothing: it holds no theorem"] }
  -- What the statements must lead to.
  let mineNames := mine.foldl (fun held info => held.insert info.name) ({} : NameSet)
  let ownNames := own.foldl (fun held info => held.insert info.name) ({} : NameSet)
  let printers := mine.filter fun info => info matches .defnInfo _ | .opaqueInfo _ && ["printTables", "main"].contains (shown info.name).getString!
  if replays && printers.isEmpty then return { faults := faults ++ refused ++ [s!"{module} prints no table: it has no printTables and no main"] }
  let speaks := theorems.map fun info => (info, reach env ownNames.contains false {} info.type.getUsedConstants.toList |>.toList)
  let printed := reach env (fun name => mineNames.contains name && !printers.any (·.name == name)) false {}
    (printers.flatMap fun info => info.getUsedConstantsAsSet.toList)
  let anchors : NameSet :=
    if replays then grown (speaks.map (·.2)) printed
    else code.foldl (fun held info => held.insert info.name) {}
  -- A function typed by hand beside the printed ones is a copy no test replays. A predicate only says what is meant.
  let unrun := fun name => replays && !printed.contains name && !structural env name &&
    (env.find? name).any fun info => info matches .defnInfo _ | .opaqueInfo _ && !isPredicate info.type && written env info
  let beside := speaks.filterMap fun (info, spoken) =>
    match spoken.filter unrun with
    | [] => none
    | names => some s!"{module}: {shown info.name} speaks of {names.map shown}, which the table it prints never runs"
  let about := speaks.filter (·.2.any anchors.contains) |>.map (·.1)
  -- The same theorems with the code's bodies gone.
  let gone := if replays then mineNames else code.foldl (fun held info => held.insert info.name) ({} : NameSet)
  let isGone := fun name => gone.contains name && !structural env name && (env.find? name).any (· matches .defnInfo _ | .opaqueInfo _)
  let bare ← rebuildAll libraries own fun info =>
    if isGone info.name then .typeOnly
    else match info with
      | .inductInfo held => if gone.contains info.name && isPredicate held.type then .nothing else .whole
      | _ => .whole
  let isHelper := fun name => ownNames.contains name && !isGone name && !structural env name
  let mut empty := []
  for info in about do
    let survives := (bare.tried.find? info.name).any Option.isNone
    if survives || (← automatic env isGone isHelper info.type) then empty := info :: empty
  let real := about.filter fun info => !empty.any (·.name == info.name)
  let used := reach env mineNames.contains true {} (real.map (·.name))
  let subject := if replays then "the table it prints" else s!"{shipped}"
  let idle := theorems.filterMap fun info =>
    if used.contains info.name then none
    else if empty.any (·.name == info.name) then some s!"{module}: {shown info.name} says nothing about the code: it holds whatever {subject} does"
    else some s!"{module}: {shown info.name} is about nothing in {subject}, and no proof that is uses it"
  return {
    faults := faults ++ refused ++ idle ++ beside ++ (if real.isEmpty then [s!"{module} proves nothing about {subject}"] else [])
    notes := [s!"{module}: {real.length} theorems about {subject}, {theorems.length - real.length} lemmas under them"] }

/-- The opaque `Float` functions that the definitions in `next` are built on, which no proof can look inside. -/
partial def opaques (env : Environment) (own : Name → Bool) (seen : NameSet) : List Name → List Name
  | [] => []
  | name :: next =>
    if seen.contains name || !(own name || (`Float).isPrefixOf name) then opaques env own seen next
    else match env.find? name with
      | some (.opaqueInfo _) => name :: opaques env own (seen.insert name) next
      | some (.defnInfo held) => opaques env own (seen.insert name) (held.value.getUsedConstants.toList ++ next)
      | _ => opaques env own (seen.insert name) next

def covers (shipped : Name) (proofs : List Name) : IO Answer := do
  let env ← load (shipped :: proofs)
  let named := constants env proofs |>.filter (· matches .thmInfo _) |>.flatMap (·.type.getUsedConstants.toList)
  let own := constants env [shipped]
  let mine := own.filter fun info => info matches .defnInfo _ && written env info && !structural env info.name
  let unnamed := mine.map (·.name) |>.filter (!named.contains ·)
  let bare := unnamed.map fun name => (name, opaques env (fun one => own.any (·.name == one)) {} [name])
  return {
    faults := (if mine.isEmpty then [s!"{shipped} defines nothing"] else []) ++
      (bare.filter (·.2.isEmpty)).map fun (name, _) => s!"{shipped}: no theorem is about {shown name}"
    notes := (bare.filter (!·.2.isEmpty)).map (fun (name, why) => s!"{shipped}: {shown name} is NOT PROVED: Lean cannot look inside {why}") ++
      [s!"{shipped}: theorems name {mine.length - bare.length} of {mine.length} shipped definitions"] }

def tool (module : Name) : IO Answer := do
  let env ← load [module]
  return { faults := constants env [module] |>.filter (fun info => info matches .thmInfo _ && written env info) |>.map fun info =>
    s!"{module} is listed as a tool but holds a theorem, {shown info.name}: give it a real tie or delete the theorem" }

def run (job : String) : IO Answer := do
  let [kind, module, rest] := job.splitOn ":" | return { faults := [s!"no such job: {job}"] }
  let others := rest.splitOn "," |>.filter (· != "") |>.map (·.toName)
  match kind with
  | "proves" =>
    if others.isEmpty then return { faults := [s!"{module}: no shipped module is named, so nothing here is about the code users run"] }
    proves module.toName others false
  | "replays" => proves module.toName [] true
  | "covers" => covers module.toName others
  | "tool" => tool module.toName
  | _ => return { faults := [s!"no such job: {job}"] }

end ProofGuard

def main (jobs : List String) : IO UInt32 := do
  initSearchPath (← findSysroot)
  if jobs.isEmpty then IO.eprintln "proof-guard: nothing to audit"; return 1
  let mut failed := false
  for job in jobs do
    let answer ← try ProofGuard.run job catch problem => pure { faults := [s!"{job}: {problem}"] }
    if answer.faults.isEmpty then
      for note in answer.notes do IO.println s!"proof-guard: {note}"
    for fault in answer.faults do
      failed := true
      IO.eprintln s!"proof-guard: {fault}"
  IO.Process.exit (if failed then 1 else 0)
