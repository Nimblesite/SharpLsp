//! Lean's own word on every law. The laws manifest is only a record, so each run builds
//! the laws' modules with the project's Lake and asks Lean what each theorem rests on.
//! Implements [VERIFY-ADAPTERS-LEANTESTING], [VERIFY-INVARIANTS-SOUNDNESS].

use std::collections::BTreeSet;
use std::path::Path;

use lspkit_server::verify::VerifyError;
use lspkit_server::verify::adapters::lean_audit::{AxiomAudit, audited_source, split_audit};
use lspkit_server::verify::process::{CheckTarget, ProcessOutput, run_command_bounded};
use lspkit_server::verify::state::{AxiomUsage, ObligationFacts, classify_obligation};
use lspkit_server::verify::wire::{
    DiagnosticSeverityKind, SourceRange, UnknownReason, Verdict, VerifyDiagnostic,
};
use serde::Deserialize;

use super::project::Law;
use crate::verifiers::unknown;

/// What Lean said about one law.
#[derive(Debug, Clone, PartialEq)]
pub struct Proof {
    /// Proved only when Lean checked the theorem and it rests on standard axioms.
    pub verdict: Verdict,
    /// Why it is not proved.
    pub reason: Option<String>,
    /// Axioms beyond Lean's own.
    pub axioms: Vec<String>,
}

impl Proof {
    /// A theorem Lean did not accept.
    fn rejected(reason: String) -> Self {
        Self {
            verdict: Verdict::Failed,
            reason: Some(reason),
            axioms: Vec::new(),
        }
    }
}

/// The Lake project and how long one command may take.
#[derive(Debug, Clone, Copy)]
pub struct Lake<'a> {
    /// The `lake` executable.
    pub program: &'a Path,
    /// The folder its `lakefile` is in.
    pub directory: &'a Path,
    /// Seconds one command may take.
    pub timeout: u64,
}

impl Lake<'_> {
    /// Run `lake` with `args`.
    async fn run(&self, args: &[&str]) -> Result<ProcessOutput, VerifyError> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        run_command_bounded(self.program, &args, Some(self.directory), &[], self.timeout).await
    }

    /// Lean's answer for each of `laws`, in order.
    pub async fn check(&self, laws: &[Law]) -> Result<Vec<Proof>, VerifyError> {
        let modules: BTreeSet<&str> = laws
            .iter()
            .filter(|law| speakable(law))
            .map(|law| law.lean_module.as_str())
            .collect();
        let failures = self.build(&modules).await?;
        let built: Vec<&Law> = laws
            .iter()
            .filter(|law| speakable(law) && failure_of(&failures, law).is_none())
            .collect();
        let mut audited = self.audit(&built).await?.into_iter();
        Ok(laws
            .iter()
            .map(|law| {
                if !speakable(law) {
                    return unspeakable();
                }
                match failure_of(&failures, law) {
                    Some(why) => Proof::rejected(why.to_owned()),
                    None => audited.next().unwrap_or_else(unspeakable),
                }
            })
            .collect())
    }

    /// Build `modules` together, then one by one when that fails, so a broken module
    /// never takes the others' verdicts with it. Returns each failure and its first error.
    async fn build(&self, modules: &BTreeSet<&str>) -> Result<Vec<(String, String)>, VerifyError> {
        if modules.is_empty() {
            return Ok(Vec::new());
        }
        let mut together = vec!["build"];
        together.extend(modules);
        if self.run(&together).await?.success {
            return Ok(Vec::new());
        }
        let mut failures = Vec::new();
        for module in modules {
            let output = self.run(&["build", module]).await?;
            if !output.success {
                failures.push(((*module).to_owned(), first_error(&output)));
            }
        }
        Ok(failures)
    }

    /// Ask Lean about theorems whose modules are built.
    async fn audit(&self, laws: &[&Law]) -> Result<Vec<Proof>, VerifyError> {
        if laws.is_empty() {
            return Ok(Vec::new());
        }
        let (probe, first) = probe(laws);
        let scratch = CheckTarget::prepare(self.directory, Some(&probe), "lean")?;
        let output = self
            .run(&["env", "lean", "--json", &scratch.path_string()])
            .await?;
        Ok(answers(&output.stdout, first, laws.len()))
    }
}

/// Lean source asking, per law, for its axioms and then for its declaration, and the
/// zero-based line of the first question.
fn probe(laws: &[&Law]) -> (String, i64) {
    let modules: BTreeSet<&str> = laws.iter().map(|law| law.lean_module.as_str()).collect();
    let names: Vec<String> = laws.iter().map(|law| law.theorem.clone()).collect();
    let imports = commands("import", modules.iter().copied());
    let declarations = commands("#print", names.iter().map(String::as_str));
    let first = crate::verifiers::count(modules.len());
    (audited_source(&imports, &names) + &declarations, first)
}

/// One line per name: `command name`.
fn commands<'a>(command: &str, names: impl Iterator<Item = &'a str>) -> String {
    names.flat_map(|name| [command, " ", name, "\n"]).collect()
}

/// Read the answers to [`probe`]'s questions about `laws` theorems.
fn answers(stdout: &str, first: i64, laws: usize) -> Vec<Proof> {
    let said: Vec<VerifyDiagnostic> = stdout.lines().filter_map(message).collect();
    let declarations = first.saturating_add(crate::verifiers::count(laws));
    let line_of = |base: i64, law: usize| base.saturating_add(crate::verifiers::count(law));
    let on = |line: i64| {
        said.iter()
            .find(move |found| found.range.start_line == line)
    };
    let (_, audits) = split_audit(said.clone(), first, laws);
    audits
        .into_iter()
        .enumerate()
        .map(|(law, audit)| {
            let failed = on(line_of(first, law))
                .filter(|found| found.severity == DiagnosticSeverityKind::Error);
            match (failed, on(line_of(declarations, law))) {
                (Some(error), _) => Proof::rejected(error.message.clone()),
                (None, Some(found)) if declares_theorem(&found.message) => proved_by(audit),
                (None, _) => Proof {
                    verdict: unknown(UnknownReason::Unsupported),
                    reason: Some("Lean does not list this name as a theorem.".to_owned()),
                    axioms: Vec::new(),
                },
            }
        })
        .collect()
}

/// Whether `#print` described a theorem: a `def` of the same name proves nothing.
fn declares_theorem(printed: &str) -> bool {
    printed
        .split_whitespace()
        .take_while(|word| !word.contains(':'))
        .any(|word| word == "theorem")
}

/// Classify a theorem Lean accepted by what it rests on.
fn proved_by(audit: AxiomAudit) -> Proof {
    let verdict = classify_obligation(ObligationFacts {
        accepted: true,
        has_hole: audit.uses_sorry,
        out_of_fuel: false,
        axiom_usage: AxiomUsage::from_flags(audit.depends_on_axiom(), false),
    });
    let reason = match (audit.uses_sorry, audit.custom.is_empty()) {
        (true, _) => Some("The proof is unfinished: it uses `sorry`.".to_owned()),
        (false, false) => Some(format!("It assumes {}.", audit.custom.join(", "))),
        (false, true) => (!audit.audited).then(|| "Lean gave no axiom report.".to_owned()),
    };
    Proof {
        verdict,
        reason,
        axioms: audit.custom,
    }
}

/// A law Lean cannot be asked about.
fn unspeakable() -> Proof {
    Proof {
        verdict: unknown(UnknownReason::Unsupported),
        reason: Some("The laws manifest names no Lean module and theorem to check.".to_owned()),
        axioms: Vec::new(),
    }
}

/// Whether `law` names a module and a theorem that are Lean names and nothing more: they
/// are written into a Lean file and a command line.
fn speakable(law: &Law) -> bool {
    [&law.lean_module, &law.theorem].into_iter().all(|name| {
        name.split('.').all(|part| {
            part.starts_with(|first: char| first.is_alphabetic() || first == '_')
                && part
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || "_'!?".contains(ch))
        })
    })
}

/// The build error of the module that declares `law`, if it failed.
fn failure_of<'a>(failures: &'a [(String, String)], law: &Law) -> Option<&'a str> {
    let failed = failures.iter().find(|(name, _)| *name == law.lean_module);
    failed.map(|(_, why)| why.as_str())
}

/// The first line Lake marks as an error.
fn first_error(output: &ProcessOutput) -> String {
    let mut lines = output.stdout.lines().chain(output.stderr.lines());
    let error = lines.find_map(|line| line.trim().strip_prefix("error: "));
    error.unwrap_or("`lake build` failed.").to_owned()
}

/// One `lean --json` line.
#[derive(Debug, Deserialize)]
struct Message {
    /// `error`, `warning` or `information`.
    severity: String,
    /// The text.
    data: String,
    /// Where it starts.
    pos: Position,
}

/// A one-based line and zero-based column.
#[derive(Debug, Deserialize)]
struct Position {
    /// One-based line.
    line: i64,
    /// Zero-based column.
    column: i64,
}

/// Parse one `lean --json` line.
fn message(line: &str) -> Option<VerifyDiagnostic> {
    let found: Message = serde_json::from_str(line.trim()).ok()?;
    let start = crate::verifiers::zero_based(found.pos.line);
    Some(VerifyDiagnostic {
        message: found.data,
        severity: match found.severity.as_str() {
            "error" => DiagnosticSeverityKind::Error,
            "warning" => DiagnosticSeverityKind::Warning,
            _ => DiagnosticSeverityKind::Information,
        },
        code: None,
        range: SourceRange {
            start_line: start,
            start_col: found.pos.column,
            end_line: start,
            end_col: found.pos.column,
        },
        related: Vec::new(),
    })
}

#[cfg(test)]
#[path = "kernel_tests.rs"]
mod tests;
