# Verification design decisions

The [generic UI spec](../../specs/FORMAL-VERIFICATION-SPEC.md) governs the [mockups](README.md). [VERIFY-GENERIC] supersedes the original provider list and packaging decisions.

- **R1 · Ownership** — lspkit supplies the engine and shared views through existing packages. SharpLsp integrates the host and editor. All views read the same signals rooted in App. [VERIFY-INVARIANTS-STATE]
- **R2 · Scope** — Lean 4, LeanTesting, Muro and Osprey share one picker and one explorer. No default selection. The only toolbar actions are Verify All and Add a Guarantee. [VERIFY-GENERIC-NEUTRAL]
- **R3 · Capabilities** — The host supplies supported languages, installation steps, starters and actions. The editor has no system-specific branches. [VERIFY-GENERIC-CAPABILITIES]
- **R4 · Results** — A check mark requires a current proof. Running and stale describe freshness. Timeouts and exhausted budgets count as unknown. [VERIFY-MODEL-STATUS]
- **R5 · Soundness** — Conformance tests check the host against the Lean model. [VERIFY-PROOFS]
- **R6 · Evidence** — A reviewed source link is required for a method guarantee. Standalone models and generated tests contribute no method coverage. [VERIFY-INVARIANTS-SOUNDNESS]
