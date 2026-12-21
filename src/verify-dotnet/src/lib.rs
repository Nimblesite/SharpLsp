//! `SharpLsp`'s .NET formal verification bridges and proof-coverage invariants.
//! Implements [VERIFY-ADAPTERS-LEANTESTING], [VERIFY-ADAPTERS-LEANCIL],
//! [VERIFY-ADAPTERS-SIZZLE], and [VERIFY-PROOFS].
//!
//! Verifier-neutral wire models and the generic `VerificationService` live in
//! upstream `lspkit`'s `lsp-verify` crate ([VERIFY-INVARIANTS-LSPKIT]). This
//! crate owns strictly the .NET-specific code bridges, manifest/diagnostic
//! parsers, and the Lean 4 proved .NET method-coverage math
//! (`src/proofs/VerificationState.lean`).

pub mod coverage;
pub mod leancil;
pub mod leantesting;
pub mod paths;
pub mod sizzle;
