//! What the `leantesting` CLI says about the .NET side of a project: which sources
//! changed since review, which contracts no longer hold and which methods no law covers.
//! Implements [VERIFY-ADAPTERS-LEANTESTING].

use std::collections::BTreeMap;
use std::path::Path;

use lspkit_server::verify::VerifyError;
use lspkit_server::verify::process::{ProcessOutput, run_command_bounded};
use serde::Deserialize;

use super::project::Method;

/// The three read-only checks of one run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Checks {
    /// Sources that differ from the reviewed inventory, or are missing from it.
    pub stale: Vec<String>,
    /// Violated contracts: ID and message.
    pub violations: Vec<(String, String)>,
    /// Branching methods and how many a law covers.
    pub coverage: Coverage,
}

/// `leantesting coverage --format json`.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// Methods that branch.
    pub methods: i64,
    /// Those a law is anchored to.
    pub covered: i64,
    /// Uncovered methods by project-relative source path.
    #[serde(rename = "perFile")]
    pub files: BTreeMap<String, FileCoverage>,
}

/// One source's uncovered methods.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
pub struct FileCoverage {
    /// Branching methods no law covers.
    pub uncovered: Vec<Method>,
}

/// Run every check against the project `settings` marks. None writes a file.
pub async fn check(tool: &Path, settings: &Path, timeout: u64) -> Result<Checks, VerifyError> {
    let inventory = run(tool, &["inventory", "--check"], settings, timeout).await?;
    let contracts = run(tool, &["contracts"], settings, timeout).await?;
    let coverage = run(tool, &["coverage", "--format", "json"], settings, timeout).await?;
    Ok(Checks {
        stale: findings(&inventory, stale_sources(&inventory.stdout))?,
        violations: findings(&contracts, violations(&contracts.stdout))?,
        coverage: coverage_of(&coverage.stdout)?,
    })
}

/// Run one command. Exit 1 is a finding; anything else that is not success is the tool
/// refusing to answer, and never reads as a clean result.
async fn run(
    tool: &Path,
    command: &[&str],
    settings: &Path,
    timeout: u64,
) -> Result<ProcessOutput, VerifyError> {
    let mut args: Vec<String> = command.iter().map(|arg| (*arg).to_owned()).collect();
    args.extend([
        "--config".to_owned(),
        settings.to_string_lossy().into_owned(),
    ]);
    let cwd = crate::paths::directory_of(settings);
    let output = run_command_bounded(tool, &args, cwd.as_deref(), &[], timeout).await?;
    if matches!(output.exit_code, Some(0 | 1)) {
        return Ok(output);
    }
    Err(VerifyError::Other(refusal(&output.stderr)))
}

/// `found` in `output`. A command that says it found something and prints nothing readable
/// has not been understood, which is no clean result.
fn findings<T>(output: &ProcessOutput, found: Vec<T>) -> Result<Vec<T>, VerifyError> {
    if output.success || !found.is_empty() {
        return Ok(found);
    }
    let said = output.stdout.lines().next().unwrap_or_default();
    Err(VerifyError::Other(format!(
        "unreadable leantesting answer: {said}"
    )))
}

/// The tool's own words for why it could not run.
fn refusal(stderr: &str) -> String {
    let said = stderr
        .lines()
        .find_map(|line| line.strip_prefix("[leantesting] "));
    said.unwrap_or("leantesting stopped without an answer")
        .to_owned()
}

/// The sources behind `[inventory] stale: <file>` lines.
fn stale_sources(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| line.strip_prefix("[inventory] stale: "))
        .map(str::to_owned)
        .collect()
}

/// The `[contracts] <id>: <message>` lines, without the closing `PASS`/`FAIL` summary.
fn violations(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|line| line.strip_prefix("[contracts] ")?.split_once(": "))
        .filter(|(id, _)| !matches!(*id, "PASS" | "FAIL"))
        .map(|(id, message)| (id.to_owned(), message.to_owned()))
        .collect()
}

/// The JSON document `coverage` prints before its one-line summary.
fn coverage_of(stdout: &str) -> Result<Coverage, VerifyError> {
    let document = stdout.split("[coverage]").next().unwrap_or(stdout);
    serde_json::from_str(document)
        .map_err(|error| VerifyError::Other(format!("unreadable leantesting coverage: {error}")))
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
