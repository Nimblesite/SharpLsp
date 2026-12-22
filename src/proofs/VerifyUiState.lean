/-!
# Formal Verification UI State & Routing Proofs

Models and proves the VS Code verification UI functions so every UI view,
command routing rule, and wizard guard is formally verified
([VERIFY-PROOFS], [VERIFY-UI-WIZARD], [VERIFY-UI-SOLUTION-EXPLORER],
[SHARPLSP-ARCHITECTURE-NO-HALF-BAKED]):

1. **Target language selection (`verify-host.ts`):** explicit CodeAction
   `target_language` always wins; otherwise F# is first unless the solution
   contains only C# projects.
2. **Wizard target ordering (`verify-scaffold.ts`):** `discoverWizardTargets`
   strictly orders F# projects before C# projects before workspace roots.
3. **Proof folder ownership (`proof-files.ts`):** project-owned proofs and
   solution-root proofs are disjoint and partition every proof inside the
   solution so no scaffolded proof is ever invisible or duplicated.
4. **Wizard apply guard (`verify-wizard.ts`):** `applyWizardSelection`
   proceeds if and only if the workspace is trusted AND the LSP server is live.
-/

namespace VerifyUiState

/-- Target language for proof test emission (`verify-host.ts`). -/
inductive TargetLang where
  | fsharp
  | csharp
  | proof
  deriving DecidableEq, Repr

/-- Effective target language: explicit arg wins, else F# first. -/
def effectiveTargetLanguage (explicit : Option TargetLang) (hasFSharp hasCSharp : Bool) :
    TargetLang :=
  match explicit with
  | some lang => lang
  | none => if !hasFSharp && hasCSharp then .csharp else .fsharp

theorem explicit_always_wins (lang : TargetLang) (hasFSharp hasCSharp : Bool) :
    effectiveTargetLanguage (some lang) hasFSharp hasCSharp = lang := rfl

theorem fsharp_first_default (hasCSharp : Bool) :
    effectiveTargetLanguage none true hasCSharp = .fsharp := by
  cases hasCSharp <;> rfl

theorem empty_solution_defaults_fsharp :
    effectiveTargetLanguage none false false = .fsharp := rfl

theorem csharp_only_picks_csharp :
    effectiveTargetLanguage none false true = .csharp := rfl

/-- Wizard target kind (`verify-scaffold.ts`). -/
inductive TargetKind where
  | fsharp
  | csharp
  | workspace
  deriving DecidableEq, Repr

def targetRank : TargetKind → Nat
  | .fsharp => 0
  | .csharp => 1
  | .workspace => 2

theorem fsharp_before_csharp : targetRank .fsharp < targetRank .csharp := by decide

theorem csharp_before_workspace : targetRank .csharp < targetRank .workspace := by decide

/-- Order a list of target kinds the way `discoverWizardTargets` concatenates buckets. -/
def orderTargets (targets : List TargetKind) : List TargetKind :=
  targets.filter (· == .fsharp) ++
    targets.filter (· == .csharp) ++
    targets.filter (· == .workspace)

theorem orderTargets_preserves_length (targets : List TargetKind) :
    (orderTargets targets).length = targets.length := by
  induction targets with
  | nil => rfl
  | cons hd tl ih =>
    cases hd <;> simp [orderTargets] at ih ⊢ <;> omega

/-- Every adjacent pair in `orderTargets` has non-decreasing `targetRank`. -/
def rankSorted : List TargetKind → Prop
  | [] => True
  | [_] => True
  | a :: b :: rest => targetRank a ≤ targetRank b ∧ rankSorted (b :: rest)

private theorem rankSorted_append_of_le {xs ys : List TargetKind} {k : Nat}
    (hx : ∀ x ∈ xs, targetRank x ≤ k) (hy : ∀ y ∈ ys, k ≤ targetRank y)
    (hsx : rankSorted xs) (hsy : rankSorted ys) : rankSorted (xs ++ ys) := by
  induction xs with
  | nil => exact hsy
  | cons a rest ih =>
    cases rest with
    | nil =>
      cases ys with
      | nil => trivial
      | cons b bs =>
        exact ⟨Nat.le_trans (hx a (List.mem_cons_self ..)) (hy b (List.mem_cons_self ..)), hsy⟩
    | cons b bs =>
      have ⟨hab, hrest⟩ := hsx
      have hx' : ∀ x ∈ b :: bs, targetRank x ≤ k := fun x hm => hx x (List.mem_cons_of_mem a hm)
      exact ⟨hab, ih hx' hrest⟩

private theorem rankSorted_all_eq {xs : List TargetKind} {t : TargetKind}
    (h : ∀ x ∈ xs, x = t) : rankSorted xs := by
  induction xs with
  | nil => trivial
  | cons a rest ih =>
    cases rest with
    | nil => trivial
    | cons b bs =>
      have ha : a = t := h a (List.mem_cons_self ..)
      have hb : b = t := h b (List.mem_cons_of_mem a (List.mem_cons_self ..))
      have hrest : ∀ x ∈ b :: bs, x = t := fun x hm => h x (List.mem_cons_of_mem a hm)
      exact ⟨by subst ha; subst hb; exact Nat.le_refl _, ih hrest⟩

theorem orderTargets_sorted (targets : List TargetKind) : rankSorted (orderTargets targets) := by
  unfold orderTargets
  have hFs : ∀ x ∈ targets.filter (· == .fsharp), x = .fsharp := by
    intro x hx; simp at hx; exact hx.2
  have hCs : ∀ x ∈ targets.filter (· == .csharp), x = .csharp := by
    intro x hx; simp at hx; exact hx.2
  have hWs : ∀ x ∈ targets.filter (· == .workspace), x = .workspace := by
    intro x hx; simp at hx; exact hx.2
  have hFsCs : rankSorted (targets.filter (· == .fsharp) ++ targets.filter (· == .csharp)) :=
    rankSorted_append_of_le (k := 1)
      (fun x hx => by rw [hFs x hx]; decide)
      (fun y hy => by rw [hCs y hy]; decide)
      (rankSorted_all_eq hFs)
      (rankSorted_all_eq hCs)
  exact rankSorted_append_of_le (k := 2)
    (fun x hx => by
      rcases List.mem_append.mp hx with h1 | h2
      · rw [hFs x h1]; decide
      · rw [hCs x h2]; decide)
    (fun y hy => by rw [hWs y hy]; decide)
    hFsCs
    (rankSorted_all_eq hWs)

/-- Where Solution Explorer places a proof file (`proof-files.ts`). -/
inductive ProofOwner where
  | project (id : Nat)
  | solution
  | outside
  deriving DecidableEq, Repr

def classifyProof (inSolution : Bool) (deepestProject : Option Nat) : ProofOwner :=
  match deepestProject with
  | some id => .project id
  | none => if inSolution then .solution else .outside

theorem project_and_solution_disjoint (inSolution : Bool) (deepestProject : Option Nat) (p : Nat) :
    classifyProof inSolution deepestProject = .project p →
      classifyProof inSolution deepestProject ≠ .solution := by
  intro h; rw [h]; simp

theorem solution_proof_never_lost (deepestProject : Option Nat) :
    classifyProof true deepestProject ≠ .outside := by
  cases deepestProject <;> simp [classifyProof]

/-- Wizard apply decision (`verify-wizard.ts` `applyWizardSelection`). -/
inductive WizardAction where
  | refuseUntrusted
  | failNoServer
  | proceed
  deriving DecidableEq, Repr

def wizardApplyGuard (trusted serverRunning : Bool) : WizardAction :=
  if !trusted then .refuseUntrusted
  else if !serverRunning then .failNoServer
  else .proceed

theorem untrusted_never_proceeds (serverRunning : Bool) :
    wizardApplyGuard false serverRunning ≠ .proceed := by
  cases serverRunning <;> decide

theorem no_server_never_proceeds (trusted : Bool) :
    wizardApplyGuard trusted false ≠ .proceed := by
  cases trusted <;> decide

theorem proceeds_iff_trusted_and_running (trusted serverRunning : Bool) :
    wizardApplyGuard trusted serverRunning = .proceed ↔
      trusted = true ∧ serverRunning = true := by
  cases trusted <;> cases serverRunning <;> decide

/-- One verifier entry reported by the host (`VerifierInfo`).
    `id` is an opaque identifier; `displayKey` models alphabetical sort rank. -/
structure VerifierEntry where
  id : Nat
  displayKey : Nat
  available : Bool
  codeGen : Bool
  matchedExt : Bool
  deriving DecidableEq, Repr

/-- Rename a verifier's opaque identifier without changing its capabilities or display order. -/
def VerifierEntry.renameId (v : VerifierEntry) (newId : Nat) : VerifierEntry :=
  { v with id := newId }

/-- Wizard initial preselection (`[VERIFY-GENERIC-NEUTRAL]`): no system is preselected. -/
def initialPicked (_v : VerifierEntry) : Bool := false

theorem no_system_preselected (v : VerifierEntry) : initialPicked v = false := rfl

/-- Neutral display comparator: installed first, ties by alphabetical `displayKey`
    (never by verifier `id`). -/
def comesBefore (a b : VerifierEntry) : Bool :=
  match a.available, b.available with
  | true, false => true
  | false, true => false
  | _, _ => decide (a.displayKey ≤ b.displayKey)

theorem ordering_is_id_blind (a b : VerifierEntry) (idA idB : Nat) :
    comesBefore (a.renameId idA) (b.renameId idB) = comesBefore a b := by
  cases a <;> cases b <;> rfl

/-- Editor title action enablement (`sharplsp.verify.canVerify`, `sharplsp.verify.canGenerateTests`),
    derived strictly from host `VerifierInfo` (`[VERIFY-GENERIC-CAPABILITIES]`). -/
def canVerifyActive (verifiers : List VerifierEntry) : Bool :=
  verifiers.any (fun v => v.matchedExt)

def canGenerateTestsActive (verifiers : List VerifierEntry) : Bool :=
  verifiers.any (fun v => v.matchedExt && v.codeGen)

theorem generate_implies_verify (verifiers : List VerifierEntry) :
    canGenerateTestsActive verifiers = true → canVerifyActive verifiers = true := by
  simp only [canGenerateTestsActive, canVerifyActive, List.any_eq_true, Bool.and_eq_true]
  rintro ⟨v, hv, hm, _⟩
  exact ⟨v, hv, hm⟩

theorem no_codegen_disables_generate (verifiers : List VerifierEntry)
    (hNoGen : ∀ v ∈ verifiers, v.codeGen = false) :
    canGenerateTestsActive verifiers = false := by
  simp only [canGenerateTestsActive, List.any_eq_false, Bool.and_eq_true, not_and]
  intro v hv _
  rw [hNoGen v hv]
  decide

theorem active_actions_are_id_blind (verifiers : List VerifierEntry) (f : Nat → Nat) :
    canVerifyActive (verifiers.map (fun v => v.renameId (f v.id))) = canVerifyActive verifiers ∧
      canGenerateTestsActive (verifiers.map (fun v => v.renameId (f v.id))) =
        canGenerateTestsActive verifiers := by
  induction verifiers with
  | nil => simp [canVerifyActive, canGenerateTestsActive]
  | cons v vs ih =>
    rcases ih with ⟨hv, hg⟩
    simp [canVerifyActive, canGenerateTestsActive, VerifierEntry.renameId] at hv hg ⊢
    exact ⟨by rw [hv], by rw [hg]⟩

/-- Proof-folder glob inclusion (`proof-files.ts` `buildProofFileGlob`):
    standard .NET source/project extensions are never duplicated into Proofs. -/
def includedInProofGlob (isDotnetSource advertisedByVerifier : Bool) : Bool :=
  !isDotnetSource && advertisedByVerifier

theorem dotnet_source_never_in_proof_glob (advertised : Bool) :
    includedInProofGlob true advertised = false := by
  cases advertised <;> rfl

theorem non_dotnet_advertised_included :
    includedInProofGlob false true = true := rfl

end VerifyUiState
