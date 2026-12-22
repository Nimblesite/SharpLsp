/-!
Formal model of SharpLsp's .NET formal verification code-bridge invariants
([VERIFY-PROOFS], [VERIFY-INVARIANTS-SOUNDNESS], [VERIFY-ECOSYSTEM-LEANTESTING],
GitHub #717).

The verifier-neutral `Verdict` (`Proved | Failed | Unknown(reason)`) and
`Freshness` (`Current | Running | Stale`) classification & aggregation proofs
live in `lspkit/proofs/VerificationState.lean` (bound to `crates/lsp-verify`
via its Lean-emitted conformance table).

This module proves SharpLsp's .NET-specific soundness invariants:
1. A verdict counts as currently proved ONLY when `verdict = proved` AND
   `freshness = current` (a `stale` or `running` proof is never shown or
   counted as proved).
2. A model-only proof (not linked to a compiled .NET method via LeanTesting,
   LeanCIL, or Sizzle) NEVER increases .NET method proof coverage.
3. A bridged .NET method counts as proved ONLY when its verdict is `proved`,
   its freshness is `current`, its code bridge has NOT drifted, and the
   verified assembly revision matches the current source revision.
4. Passing generated tests (e.g. Muro `--backend fsharp-test` / `--backend csharp-test`)
   NEVER count as formal proofs.
-/

namespace SharpLsp.VerificationState

set_option warningAsError true

/-- Why a verification obligation has verdict `unknown` ([VERIFY-MODEL-STATUS]). -/
inductive UnknownReason where
  | missingEvidence
  | hole
  | axiomDependency
  | outOfFuel
  | timeout
  | unsupported
  | toolError
  deriving DecidableEq, Repr

/-- Soundness-first verification verdict ([VERIFY-MODEL-STATUS]). -/
inductive Verdict where
  | proved
  | failed
  | unknown (reason : UnknownReason)
  deriving DecidableEq, Repr

/-- Lifecycle freshness, kept strictly separate from `Verdict` ([VERIFY-MODEL-STATUS]). -/
inductive Freshness where
  | current
  | running
  | stale
  deriving DecidableEq, Repr

/-- Whether an evidence item is linked to a compiled .NET method or is model-only or a test. -/
inductive EvidenceOrigin where
  | bridgedMethod (drifted : Bool) (revisionMatches : Bool)
  | modelOnly
  | generatedTest
  deriving DecidableEq, Repr

/-- One tracked .NET verification item. -/
structure MethodEvidence where
  verdict : Verdict
  freshness : Freshness
  origin : EvidenceOrigin
  deriving DecidableEq, Repr

/-- Whether a verdict + freshness pair is currently proved. -/
def isEffectiveProved (v : Verdict) (f : Freshness) : Bool :=
  (v == .proved) && (f == .current)

/-- Whether an item may increment .NET compiled-method proof coverage. -/
def countsTowardMethodCoverage (e : MethodEvidence) : Bool :=
  match e.origin with
  | .bridgedMethod drifted revisionMatches =>
    isEffectiveProved e.verdict e.freshness && !drifted && revisionMatches
  | .modelOnly => false
  | .generatedTest => false

theorem stale_never_effectively_proved (v : Verdict) :
    isEffectiveProved v .stale = false := by
  cases v <;> simp [isEffectiveProved]

theorem running_never_effectively_proved (v : Verdict) :
    isEffectiveProved v .running = false := by
  cases v <;> simp [isEffectiveProved]

theorem effective_proved_iff (v : Verdict) (f : Freshness) :
    isEffectiveProved v f = true ↔ v = .proved ∧ f = .current := by
  cases v <;> cases f <;> simp [isEffectiveProved]

theorem model_only_never_increases_method_coverage (v : Verdict) (f : Freshness) :
    countsTowardMethodCoverage { verdict := v, freshness := f, origin := .modelOnly } = false := by
  rfl

theorem generated_test_never_increases_method_coverage (v : Verdict) (f : Freshness) :
    countsTowardMethodCoverage { verdict := v, freshness := f, origin := .generatedTest } = false := by
  rfl

theorem drifted_bridge_never_counts_proved (v : Verdict) (f : Freshness) (revMatch : Bool) :
    countsTowardMethodCoverage
      { verdict := v, freshness := f, origin := .bridgedMethod true revMatch } = false := by
  cases v <;> cases f <;> cases revMatch <;> simp [countsTowardMethodCoverage, isEffectiveProved]

theorem mismatched_revision_never_counts_proved (v : Verdict) (f : Freshness) (drifted : Bool) :
    countsTowardMethodCoverage
      { verdict := v, freshness := f, origin := .bridgedMethod drifted false } = false := by
  cases v <;> cases f <;> cases drifted <;> simp [countsTowardMethodCoverage, isEffectiveProved]

theorem method_coverage_iff (e : MethodEvidence) :
    countsTowardMethodCoverage e = true ↔
      e.verdict = .proved ∧ e.freshness = .current ∧ e.origin = .bridgedMethod false true := by
  cases e with
  | mk v f o =>
    cases o with
    | modelOnly => simp [countsTowardMethodCoverage]
    | generatedTest => simp [countsTowardMethodCoverage]
    | bridgedMethod drifted revMatch =>
      cases v <;> cases f <;> cases drifted <;> cases revMatch <;> simp [countsTowardMethodCoverage, isEffectiveProved]

/-- Count how many items in a list legitimately contribute to .NET method proof coverage. -/
def provedMethodCount (items : List MethodEvidence) : Nat :=
  (items.filter countsTowardMethodCoverage).length

theorem adding_model_only_preserves_method_count (v : Verdict) (f : Freshness)
    (items : List MethodEvidence) :
    provedMethodCount ({ verdict := v, freshness := f, origin := .modelOnly } :: items) =
      provedMethodCount items := by
  simp [provedMethodCount, countsTowardMethodCoverage]

theorem adding_generated_test_preserves_method_count (v : Verdict) (f : Freshness)
    (items : List MethodEvidence) :
    provedMethodCount ({ verdict := v, freshness := f, origin := .generatedTest } :: items) =
      provedMethodCount items := by
  simp [provedMethodCount, countsTowardMethodCoverage]

-- ── R5 Conformance Table Emitter ─────────────────────────────────────────────

private def allUnknownReasons : List UnknownReason :=
  [ .missingEvidence
  , .hole
  , .axiomDependency
  , .outOfFuel
  , .timeout
  , .unsupported
  , .toolError
  ]

private def allVerdicts : List Verdict :=
  [.proved, .failed] ++ allUnknownReasons.map Verdict.unknown

private def allFreshness : List Freshness :=
  [.current, .running, .stale]

private def allOrigins : List EvidenceOrigin :=
  [ .bridgedMethod false true
  , .bridgedMethod true true
  , .bridgedMethod false false
  , .bridgedMethod true false
  , .modelOnly
  , .generatedTest
  ]

private def reasonToJson : UnknownReason → String
  | .missingEvidence => "{\"kind\":\"MissingEvidence\"}"
  | .hole => "{\"kind\":\"Hole\"}"
  | .axiomDependency => "{\"kind\":\"AxiomDependency\"}"
  | .outOfFuel => "{\"kind\":\"OutOfFuel\"}"
  | .timeout => "{\"kind\":\"Timeout\"}"
  | .unsupported => "{\"kind\":\"Unsupported\"}"
  | .toolError => "{\"kind\":\"ToolError\"}"

private def verdictToJson : Verdict → String
  | .proved => "{\"kind\":\"Proved\"}"
  | .failed => "{\"kind\":\"Failed\"}"
  | .unknown r => "{\"kind\":\"Unknown\",\"reason\":" ++ reasonToJson r ++ "}"

private def freshnessToJson : Freshness → String
  | .current => "{\"kind\":\"Current\"}"
  | .running => "{\"kind\":\"Running\"}"
  | .stale => "{\"kind\":\"Stale\"}"

private def boolToJson : Bool → String
  | false => "false"
  | true => "true"

private def originToJson : EvidenceOrigin → String
  | .bridgedMethod drifted revMatch =>
    "{\"kind\":\"BridgedMethod\",\"drifted\":" ++ boolToJson drifted
      ++ ",\"revision_matches\":" ++ boolToJson revMatch ++ "}"
  | .modelOnly => "{\"kind\":\"ModelOnly\"}"
  | .generatedTest => "{\"kind\":\"GeneratedTest\"}"

private def coverageRows : List String :=
  allVerdicts.flatMap fun v =>
    allFreshness.flatMap fun f =>
      allOrigins.map fun o =>
        let counts := countsTowardMethodCoverage { verdict := v, freshness := f, origin := o }
        "    {\"verdict\":" ++ verdictToJson v
          ++ ",\"freshness\":" ++ freshnessToJson f
          ++ ",\"origin\":" ++ originToJson o
          ++ ",\"counts_toward_method_coverage\":" ++ boolToJson counts ++ "}"

/-- Emit the canonical R5 conformance table checked in CI (`make _proofs-lean`). -/
def emitConformanceJson : String :=
  "{\n"
    ++ "  \"counts_toward_method_coverage\": [\n"
    ++ String.intercalate ",\n" coverageRows ++ "\n"
    ++ "  ]\n"
    ++ "}\n"

end SharpLsp.VerificationState

def main : IO Unit :=
  IO.print SharpLsp.VerificationState.emitConformanceJson
