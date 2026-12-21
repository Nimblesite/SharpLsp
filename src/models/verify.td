typeDiagram

# Wire models for SharpLsp's multi-verifier formal verification subsystem.
# Implements [VERIFY-MODEL] and designed for extraction to lspkit's lsp-verify
# and lsp-verify-ui ([VERIFY-INVARIANTS-LSPKIT], lspkit#82).
# Field names are snake_case on both sides of the wire.

# ---------------------------------------------------------------------------
# Status, kinds, and source coordinates — [VERIFY-MODEL-STATUS]
# ---------------------------------------------------------------------------

# Soundness-first verification status. Only Proved means kernel-accepted with
# zero holes, zero custom axioms, and within resource bounds.
union VerificationStatus {
  Proved
  Failed
  Unknown
  OutOfFuel
  Running
  Stale
}

# Semantic kind of a verified declaration or proof obligation.
union ObligationKind {
  Theorem
  Spec
  Run
  Evidence
  Protocol
  Choreography
  Family
  Temporal
  Contract
  Axiom
  Hole
  CodeBridge
}

# Diagnostic severity matching LSP DiagnosticSeverity.
union DiagnosticSeverityKind {
  Error
  Warning
  Information
  Hint
}

# Interactive stepping command for frontier-based provers (Rocq/Coq, F*).
union FrontierAction {
  StepForward
  StepBackward
  VerifyToCursor
  VerifyAll
  Reset
}

# Kind of generated verification artifact.
union ArtifactKind {
  FSharpTest
  CSharpTest
  LeanProof
  CSharpCode
  CilExtraction
  ConformanceVectors
  ProtocolDiagram
}

# Target language for scaffolding, coverage bridges, and test generation.
# F# is first-class and listed first.
union TargetLanguage {
  FSharp
  CSharp
  Proof
}

# Zero-based source span inside a document.
type SourceRange {
  start_line: Int
  start_col: Int
  end_line: Int
  end_col: Int
}

# Source location with an optional descriptive label (e.g. party or symbol).
type SourceLocation {
  file_path: String
  range: SourceRange
  label: Option<String>
}

# ---------------------------------------------------------------------------
# Capabilities and tool detection — [VERIFY-ARCHITECTURE]
# ---------------------------------------------------------------------------

# Capability matrix advertised by one verifier backend. The UI derives every
# tab, toolbar button, and empty state strictly from these flags.
type VerifierCapabilities {
  continuous_check: Bool
  proof_goals: Bool
  frontier_stepping: Bool
  hole_synthesis: Bool
  counterexamples: Bool
  protocol_visuals: Bool
  code_generation: Bool
  code_bridge: Bool
  interactive_queries: Bool
  proof_mutation: Bool
  axiom_audit: Bool
}

# Description and availability of one registered verifier backend.
type VerifierInfo {
  id: String
  display_name: String
  summary: String
  extensions: List<String>
  manifest_files: List<String>
  capabilities: VerifierCapabilities
  available: Bool
  version: Option<String>
  install_hint: String
  homepage: String
  enabled: Bool
}

# Payload of `experimental.lspVerify` and `sharplsp.lspVerify.capabilities`.
type VerifyCapabilities {
  verifiers: List<VerifierInfo>
}

# Tool probe entry returned by `sharplsp.lspVerify.detectTools`.
type ToolDetectionEntry {
  verifier_id: String
  display_name: String
  available: Bool
  version: Option<String>
  resolved_path: Option<String>
  install_hint: String
  detected_files: List<String>
}

# Result of `sharplsp.lspVerify.detectTools`.
type ToolDetectionReport {
  tools: List<ToolDetectionEntry>
  active_verifiers: List<String>
  workspace_root: Option<String>
}

# ---------------------------------------------------------------------------
# Obligations, diagnostics, coverage, counterexamples, and protocol graphs
# ---------------------------------------------------------------------------

# Structured verification diagnostic with multi-location related information.
type VerifyDiagnostic {
  message: String
  severity: DiagnosticSeverityKind
  code: Option<String>
  range: SourceRange
  related: List<SourceLocation>
}

# Bidirectional link between a .NET method (F# or C#) and a formal theorem.
type CodeBridgeLink {
  source_file: String
  source_range: SourceRange
  symbol_name: String
  source_language: TargetLanguage
  proof_file: String
  proof_range: SourceRange
  theorem_name: String
  drifted: Bool
  drift_reason: Option<String>
}

# Per-verifier .NET method proof coverage metrics.
type ProofCoverageSummary {
  verifier_id: String
  total_methods: Int
  proved_methods: Int
  drifted_links: Int
  coverage_percent: Int
  unproved_symbols: List<SourceLocation>
}

# One verified symbol, proof obligation, protocol check, or code-bridge law.
type VerificationObligation {
  id: String
  name: String
  verifier_id: String
  kind: ObligationKind
  status: VerificationStatus
  file_path: String
  range: SourceRange
  detail: Option<String>
  reason: Option<String>
  doc: Option<String>
  axioms: List<String>
  duration_ms: Option<Int>
  fuel_used: Option<Int>
  has_hole: Bool
  parties: List<SourceLocation>
  bridge: Option<CodeBridgeLink>
}

# One emitted test file, proof file, extraction, or conformance vector set.
type GeneratedArtifact {
  id: String
  verifier_id: String
  kind: ArtifactKind
  title: String
  file_path: String
  source_file: String
  source_definition: Option<String>
  source_line: Option<Int>
  test_count: Option<Int>
  skipped_count: Option<Int>
}

# Variable binding inside a counterexample trace step.
type CounterexampleBinding {
  name: String
  type_name: String
  value: String
}

# One execution step in a counterexample trace.
type CounterexampleStep {
  step_index: Int
  label: String
  location: Option<SourceLocation>
  bindings: List<CounterexampleBinding>
}

# Structured counterexample produced by SMT, Dafny, CsVerify, or oracle fuzzing.
type CounterexampleTrace {
  verifier_id: String
  obligation_id: String
  title: String
  summary: String
  steps: List<CounterexampleStep>
}

# Node in a protocol session, choreography, or keyed-family diagram.
type ProtocolNode {
  id: String
  label: String
  kind: String
  location: Option<SourceLocation>
}

# Transition edge in a protocol diagram.
type ProtocolEdge {
  from: String
  to: String
  label: String
  refusal_reason: Option<String>
}

# Visualizable protocol/session/choreography graph for the Workbench.
type ProtocolDiagram {
  verifier_id: String
  name: String
  kind: String
  mermaid: String
  nodes: List<ProtocolNode>
  edges: List<ProtocolEdge>
}

# Verification result for a single file.
type VerificationFileReport {
  file_path: String
  verifier_id: String
  generation: Int
  status: VerificationStatus
  duration_ms: Int
  frontier_line: Option<Int>
  obligations: List<VerificationObligation>
  diagnostics: List<VerifyDiagnostic>
  artifacts: List<GeneratedArtifact>
  counterexamples: List<CounterexampleTrace>
  diagrams: List<ProtocolDiagram>
  coverage: Option<ProofCoverageSummary>
}

# Aggregated verification result across the workspace.
type VerificationWorkspaceReport {
  generation: Int
  status: VerificationStatus
  proved_count: Int
  failed_count: Int
  unknown_count: Int
  out_of_fuel_count: Int
  files: List<VerificationFileReport>
  coverage: List<ProofCoverageSummary>
}

# ---------------------------------------------------------------------------
# Interactive Proof State (Infoview), Stepping, Holes, Queries, and Traces
# ---------------------------------------------------------------------------

# One local hypothesis in the active proof goal context.
type HypothesisItem {
  name: String
  type_expr: String
  value: Option<String>
  is_inaccessible: Bool
}

# One open proof goal, shelf goal, or hole obligation.
type ProofGoal {
  index: Int
  label: Option<String>
  hypotheses: List<HypothesisItem>
  expected_type: String
  is_shelf: Bool
  is_hole: Bool
  suggested_tactics: List<String>
}

# Live cursor-driven Proof State snapshot shown in the Proof Workbench Infoview.
type ProofStateSnapshot {
  file_path: String
  verifier_id: String
  line: Int
  character: Int
  generation: Int
  status: VerificationStatus
  active_obligation: Option<String>
  frontier_line: Option<Int>
  goals: List<ProofGoal>
  messages: List<VerifyDiagnostic>
  can_fill_hole: Bool
  hole_definition: Option<String>
}

# Parameters of `sharplsp.lspVerify.verifyFile`.
type VerifyFileParams {
  file_path: String
  verifier_id: Option<String>
  content: Option<String>
  fuel: Option<Int>
  timeout_secs: Option<Int>
  generate_tests: Option<Bool>
}

# Parameters of `sharplsp.lspVerify.verifyWorkspace`.
type VerifyWorkspaceParams {
  workspace_root: Option<String>
  verifier_ids: Option<List<String>>
  generate_tests: Option<Bool>
}

# Parameters of `sharplsp.lspVerify.proofState`.
type ProofStateParams {
  file_path: String
  line: Int
  character: Int
  verifier_id: Option<String>
  content: Option<String>
}

# Parameters of `sharplsp.lspVerify.stepFrontier`.
type FrontierStepParams {
  file_path: String
  action: FrontierAction
  cursor_line: Int
  verifier_id: Option<String>
  content: Option<String>
}

# Result of `sharplsp.lspVerify.stepFrontier`.
type FrontierStepResult {
  file_path: String
  verifier_id: String
  frontier_line: Option<Int>
  proof_state: ProofStateSnapshot
}

# Parameters of `sharplsp.lspVerify.fillHole`.
type FillHoleParams {
  file_path: String
  definition: String
  verifier_id: Option<String>
  bound: Option<Int>
  fuel: Option<Int>
}

# Single document replacement returned by hole synthesis or tactic suggestions.
type TextReplacement {
  range: SourceRange
  new_text: String
}

# Result of `sharplsp.lspVerify.fillHole`.
type HoleFillResult {
  file_path: String
  verifier_id: String
  definition: String
  succeeded: Bool
  summary: String
  replacement: Option<TextReplacement>
  updated_content: Option<String>
}

# Parameters of `sharplsp.lspVerify.query`.
type VerifierQueryParams {
  file_path: String
  query: String
  verifier_id: Option<String>
  content: Option<String>
}

# Result of `sharplsp.lspVerify.query`.
type VerifierQueryResult {
  verifier_id: String
  query: String
  succeeded: Bool
  output: String
  duration_ms: Int
  diagnostics: List<VerifyDiagnostic>
}

# Parameters of `sharplsp.lspVerify.traceStep`.
type TraceStepParams {
  file_path: String
  protocol: Option<String>
  events_ndjson: Option<String>
  generate: Option<Bool>
  limit: Option<Int>
  max_steps: Option<Int>
  verifier_id: Option<String>
}

# One stepped event in a protocol trace session.
type TraceEventEntry {
  line: Int
  raw_json: String
  summary: String
  accepted: Bool
}

# Result of `sharplsp.lspVerify.traceStep`.
type TraceStepResult {
  verifier_id: String
  protocol: String
  kind: String
  ok: Bool
  events_accepted: Int
  actions_covered: Int
  actions_total: Int
  branches_covered: Int
  branches_total: Int
  finished_count: Int
  instance_count: Int
  steps: List<TraceEventEntry>
  expected_next: List<String>
  violation_reason: Option<String>
  generated_ndjson: Option<String>
}

# Parameters of `sharplsp.lspVerify.generateTests`.
type GenerateTestsParams {
  file_path: String
  target_language: TargetLanguage
  impl_module: Option<String>
  output_path: Option<String>
  verifier_id: Option<String>
}

# Result of `sharplsp.lspVerify.generateTests`.
type GeneratedArtifactReport {
  verifier_id: String
  artifacts: List<GeneratedArtifact>
  summary: String
}

# Parameters of `sharplsp.lspVerify.scaffold`.
type ScaffoldVerifyParams {
  project_path: String
  target_language: TargetLanguage
  verifiers: List<String>
  update_config: Bool
  include_test_bridge: Bool
}

# Result of `sharplsp.lspVerify.scaffold`.
type ScaffoldVerifyResult {
  created_files: List<String>
  updated_files: List<String>
  primary_proof_file: Option<String>
  summary: String
}
