//! Osprey: programs whose promises are checked before they compile. A file's promises
//! are read from its syntax tree and judged by the compiler's own check of the whole
//! project. Implements [VERIFY-ADAPTERS-OSPREY].

use std::path::{Path, PathBuf};
use std::time::Instant;

use async_trait::async_trait;
use lspkit_server::verify::adapters::{ToolVerifierSpec, probe_tool_verifier_info};
use lspkit_server::verify::process::{CheckTarget, ProcessOutput, run_command_bounded};
use lspkit_server::verify::wire::{
    VerificationFileReport, VerifierCapabilities, VerifierInfo, VerifyFileParams,
};
use lspkit_server::verify::{VerifierBackend, VerifyContext, VerifyError, paths as engine_paths};
use serde::Deserialize;

use super::saved_text;
use crate::config_verify::VerifierId;
use crate::paths;

mod promises;
mod report;

/// This system.
const SYSTEM: VerifierId = VerifierId::Osprey;

/// The file that marks a project.
const PROJECT_FILE: &str = "osprey.toml";

/// Source extensions, one per syntax.
const EXTENSIONS: [&str; 2] = ["osp", "ospml"];

/// What the UI says about this system.
const SPEC: ToolVerifierSpec = ToolVerifierSpec {
    id: SYSTEM.name(),
    display_name: "Osprey",
    summary: "Models logic as small programs and proves they finish, have no side effects and stay in range.",
    extensions: &[".osp", ".ospml"],
    manifest_files: &[],
    binary: "osprey",
    install_hint: "https://www.ospreylang.dev/docs/installation/",
    homepage: "https://www.ospreylang.dev/docs/proofs/formal-verification/",
    version_args: &["--version"],
    env: &[],
};

/// The Osprey adapter.
#[derive(Debug)]
pub struct OspreyBackend;

#[async_trait]
impl VerifierBackend for OspreyBackend {
    fn id(&self) -> &'static str {
        SPEC.id
    }

    async fn info(&self, ctx: &VerifyContext) -> VerifierInfo {
        let capabilities = VerifierCapabilities {
            batch_check: true,
            counterexamples: false,
            code_generation: false,
            code_bridge: false,
            axiom_audit: false,
        };
        probe_tool_verifier_info(ctx, &SPEC, capabilities).await
    }

    fn handles_file(&self, file_path: &Path) -> bool {
        paths::has_extension(file_path, &EXTENSIONS)
    }

    async fn verify_file(
        &self,
        ctx: &VerifyContext,
        params: &VerifyFileParams,
    ) -> Result<VerificationFileReport, VerifyError> {
        let started = Instant::now();
        let file = engine_paths::resolve_normalized(
            Path::new(&params.file_path),
            ctx.workspace_root.as_deref(),
        );
        let program = ctx.resolve_tool(SPEC.id, SPEC.id, SPEC.binary, SPEC.install_hint)?;
        let osprey = Osprey {
            program,
            timeout: ctx.effective_timeout_secs(params.timeout_secs),
        };
        let project = project_of(&file);
        let text = match (&project, &params.content) {
            (Some(_), _) => {
                ctx.require_trust("running an Osprey project's own checkers")?;
                saved_text(&file, params)?
            }
            (None, Some(text)) => text.clone(),
            (None, None) => saved_text(&file, params)?,
        };
        let check = osprey.check(&file, project.as_deref(), &text).await?;
        let types = project.as_deref().and_then(project_types);
        let source = osprey
            .read(
                &file,
                promises::split(&text, types.as_deref()),
                check.passed,
            )
            .await?;
        let mut report = report::build(&file, &source, &check);
        report.duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        Ok(report)
    }
}

/// The directory of the nearest `osprey.toml` at or above `file`.
pub fn project_of(file: &Path) -> Option<PathBuf> {
    let marker = paths::find_upward(&paths::directory_of(file)?, PROJECT_FILE)?;
    paths::directory_of(marker)
}

/// The discipline `project` gives every source without a header of its own. A manifest that
/// cannot be read gives none: the check says what is wrong with it.
fn project_types(project: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(project.join(PROJECT_FILE)).ok()?;
    let manifest: toml::Table = toml::from_str(&manifest).ok()?;
    let types = manifest.get("project")?.get("types")?;
    types.as_str().map(str::to_owned)
}

/// Whether `proof` and `edited` belong to one Osprey project, whose check reads both.
pub fn shares_project(proof: &Path, edited: &Path) -> bool {
    let source = |path: &Path| paths::has_extension(path, &EXTENSIONS);
    let part = source(edited) || paths::has_file_name(edited, PROJECT_FILE);
    if !source(proof) || !part {
        return false;
    }
    match (project_of(proof), project_of(edited)) {
        (Some(left), Some(right)) => paths::same_native_path(&left, &right),
        _ => false,
    }
}

/// What the compiler said about the code a file belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// It accepted every file it read.
    pub passed: bool,
    /// The project's sources include the file, so its named discipline ran.
    pub disciplined: bool,
    /// Its refusals, in order.
    pub refusals: Vec<Refusal>,
}

/// One refusal and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The file it is in.
    pub file: PathBuf,
    /// Zero-based line.
    pub line: i64,
    /// Zero-based column.
    pub column: i64,
    /// What Osprey said.
    pub message: String,
}

/// `--source-graph`.
#[derive(Debug, Deserialize)]
struct SourceGraph {
    /// Every declaration of every source.
    declarations: Vec<Declared>,
}

/// One declaration.
#[derive(Debug, Deserialize)]
struct Declared {
    /// The file that declares it.
    source: String,
}

/// The compiler and how long one command may take.
struct Osprey {
    /// The `osprey` executable.
    program: PathBuf,
    /// Seconds one command may take.
    timeout: u64,
}

impl Osprey {
    /// Run `osprey <target> <action>` where `target` is, so no other folder's project can
    /// have a say in it: an untrusted workspace must not ([VERIFY-INVARIANTS-SAFETY]).
    async fn run(&self, target: &str, action: &str) -> Result<ProcessOutput, VerifyError> {
        let args = [target, action, "--no-warnings"].map(str::to_owned);
        let path = Path::new(target);
        let folder = Some(path.to_path_buf())
            .filter(|path| path.is_dir())
            .or_else(|| paths::directory_of(path));
        run_command_bounded(&self.program, &args, folder.as_deref(), &[], self.timeout).await
    }

    /// Check `file` as part of `project`. A file no project reads is checked alone, which
    /// runs no discipline ([osprey#839](https://github.com/Nimblesite/osprey/issues/839)).
    async fn check(
        &self,
        file: &Path,
        project: Option<&Path>,
        text: &str,
    ) -> Result<Check, VerifyError> {
        if let Some(project) = project {
            let project = engine_paths::normalize_string(project);
            let output = self.run(&project, "--check").await?;
            if !output.success {
                return refused(&output, None);
            }
            if self.reads(&project, file).await? {
                return Ok(Check {
                    passed: true,
                    disciplined: true,
                    refusals: Vec::new(),
                });
            }
        }
        let scratch = CheckTarget::prepare(file, Some(text), extension(file))?;
        let output = self.run(&scratch.path_string(), "--check").await?;
        if output.success {
            return Ok(Check {
                passed: true,
                disciplined: false,
                refusals: Vec::new(),
            });
        }
        refused(&output, Some((&scratch.path_string(), file)))
    }

    /// Whether `project`, which passed its check, has `file` among its sources.
    async fn reads(&self, project: &str, file: &Path) -> Result<bool, VerifyError> {
        let output = self.run(project, "--source-graph").await?;
        let graph: SourceGraph =
            serde_json::from_str(&output.stdout).map_err(|error| unreadable(&error))?;
        let mut sources = graph
            .declarations
            .iter()
            .map(|found| Path::new(&found.source));
        Ok(sources.any(|source| same_file(source, file)))
    }

    /// The promises of a file split into its syntax and the rest. A file that does not parse was refused by the check,
    /// so nothing more is known about it; one that passed must be readable.
    async fn read(
        &self,
        file: &Path,
        (tree, source): (String, promises::Source),
        passed: bool,
    ) -> Result<promises::Source, VerifyError> {
        let scratch = CheckTarget::prepare(file, Some(&tree), extension(file))?;
        let output = self.run(&scratch.path_string(), "--ast-json").await?;
        match promises::read(&output.stdout) {
            Ok(found) => Ok(source.with(found)),
            Err(error) if passed => Err(unreadable(&error)),
            Err(_) => Ok(source),
        }
    }
}

/// The refusals in a failed check's `output`, those in the scratch copy moved to the file
/// it stands for. A failure that names no place is not a verdict about anything.
fn refused(output: &ProcessOutput, copy: Option<(&str, &Path)>) -> Result<Check, VerifyError> {
    let refusals: Vec<Refusal> = output
        .stderr
        .lines()
        .filter_map(refusal)
        .map(|mut found| {
            if let Some((_, file)) =
                copy.filter(|(copy, _)| same_file(&found.file, Path::new(copy)))
            {
                file.clone_into(&mut found.file);
            }
            found
        })
        .collect();
    if refusals.is_empty() {
        let said = output.stderr.lines().find(|line| !line.trim().is_empty());
        let said = said
            .unwrap_or("osprey stopped without an answer")
            .to_owned();
        return Err(VerifyError::Other(said));
    }
    Ok(Check {
        passed: false,
        disciplined: false,
        refusals,
    })
}

/// Read `path:line:column: message` or `path:line: message`, lines counted from one, or
/// `path: message` about a whole source: a discipline its project gave it has no line.
fn refusal(line: &str) -> Option<Refusal> {
    let (place, message) = line
        .match_indices(": ")
        .find_map(|(at, _)| Some((line.get(..at)?, line.get(at + 2..)?)))?;
    let (file, line, column) = place_of(place)?;
    Some(Refusal {
        file: PathBuf::from(file),
        line: super::zero_based(line),
        column: column.max(0),
        message: message.to_owned(),
    })
}

/// The file, one-based line and column in `place`.
fn place_of(place: &str) -> Option<(&str, i64, i64)> {
    let number = |text: &str| text.parse::<i64>().ok();
    let split = |text| {
        let (rest, last) = str::rsplit_once(text, ':')?;
        Some((rest, number(last)?))
    };
    let Some((rest, last)) = split(place) else {
        let source = paths::has_extension(Path::new(place), &EXTENSIONS);
        return source.then_some((place, 1, 0));
    };
    Some(split(rest).map_or((rest, last, 0), |(file, line)| (file, line, last)))
}

/// Whether two spellings, one of them possibly through a symlink, name one file.
fn same_file(left: &Path, right: &Path) -> bool {
    let real = |path: &Path| paths::canonical_buf(path).unwrap_or_else(|| path.to_path_buf());
    paths::same_native_path(&real(left), &real(right))
}

/// The extension that selects `file`'s syntax.
fn extension(file: &Path) -> &'static str {
    let [default, layout] = EXTENSIONS;
    if paths::has_extension(file, &[layout]) {
        layout
    } else {
        default
    }
}

/// Output that is not the JSON this version documents.
fn unreadable(error: &serde_json::Error) -> VerifyError {
    VerifyError::Other(format!("unreadable osprey output: {error}"))
}

#[cfg(test)]
#[path = "osprey_tests.rs"]
mod tests;
