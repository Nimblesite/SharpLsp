//! One workflow, every system, the real tools: add, prove, break, fix, in an F# and a C#
//! project. Tests [VERIFY-GENERIC-TESTING], [VERIFY-UI-WIZARD], [VERIFY-INVARIANTS-SOUNDNESS].
//!
//! A system whose tool is not installed fails here: `make _install-verifiers` installs all.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;
use lspkit_server::verify::service::NoopEvents;
use lspkit_server::verify::wire::{
    TargetLanguage, UnknownReason, Verdict, VerificationFileReport, VerifyFileParams,
};
use lspkit_server::verify::{VerificationService, VerifyConfig, VerifyError};

use crate::config_verify::VerifierId;
use crate::verify_add::{AddParams, AddResult, add};

/// Every system, each with an edit that breaks its starter's promise.
const SYSTEMS: [(VerifierId, &str, &str); 4] = [
    (
        VerifierId::Lean,
        "keep value = value :=",
        "keep value = value + 1 :=",
    ),
    (
        VerifierId::LeanTesting,
        "keep value = value :=",
        "keep value = value + 1 :=",
    ),
    (VerifierId::Muro, "keep 1 ≡ 1", "keep 1 ≡ 2"),
    (VerifierId::Osprey, "![] = value", "![] = keep(value)"),
];

/// The project files the workflow runs in, F# first. The folder names a space, a dot and
/// letters outside ASCII.
const PROJECTS: [&str; 2] = [
    "Bücher und Core/Ledger.Core.fsproj",
    "Ledger Api/Ledger.Api.csproj",
];

/// A solution folder with both projects.
fn solution() -> anyhow::Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    for project in PROJECTS {
        write(
            &root.path().join(project),
            "<Project Sdk=\"Microsoft.NET.Sdk\" />\n",
        )?;
    }
    Ok(root)
}

/// Write `text` to `path`, creating its folder.
fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(path.parent().context("no folder")?)?;
    Ok(std::fs::write(path, text)?)
}

/// The engine as the host mounts it, in a trusted or untrusted workspace.
fn engine(root: &Path, trusted: bool) -> VerificationService {
    let backends = super::backends().map(|(_, backend)| backend);
    let service = VerificationService::new(backends.to_vec(), Arc::new(NoopEvents));
    service.set_workspace_root(Some(root.to_path_buf()));
    service.update_config(VerifyConfig {
        timeout_secs: 240,
        trusted_workspace: trusted,
        ..VerifyConfig::default()
    });
    service
}

/// Verify `file` as it is on disk.
async fn verify(
    service: &VerificationService,
    file: &Path,
) -> Result<VerificationFileReport, VerifyError> {
    let params = VerifyFileParams {
        file_path: file.to_string_lossy().into_owned(),
        verifier_id: None,
        content: None,
        fuel: None,
        timeout_secs: None,
        generate_tests: None,
    };
    service.verify_file(&params).await
}

/// Replace `from` with `to` in `file`, once.
fn edit(file: &Path, from: &str, to: &str) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(file)?;
    anyhow::ensure!(
        text.matches(from).count() == 1,
        "{from:?} is not once in {text}"
    );
    Ok(std::fs::write(file, text.replace(from, to))?)
}

/// Give `project` its first proof in `system`.
fn first_proof(root: &Path, project: &str, system: VerifierId) -> anyhow::Result<AddResult> {
    let params = AddParams {
        workspace_root: root.to_path_buf(),
        project_path: root.join(project),
        verifier: system,
    };
    add(&params)
}

#[tokio::test(flavor = "multi_thread")]
async fn every_system_adds_proves_breaks_and_fixes_the_same_way() -> anyhow::Result<()> {
    for (system, promise, lie) in SYSTEMS {
        for project in PROJECTS {
            workflow(system, project, promise, lie)
                .await
                .with_context(|| format!("{} in {project}", system.name()))?;
        }
    }
    Ok(())
}

/// Add, prove, break, fix.
async fn workflow(
    system: VerifierId,
    project: &str,
    promise: &str,
    lie: &str,
) -> anyhow::Result<()> {
    let root = solution()?;
    let service = engine(root.path(), true);
    let added = first_proof(root.path(), project, system)?;
    anyhow::ensure!(added.created.contains(&added.open_file) && added.open_file.is_file());

    let proved = verify(&service, &added.verify_file).await?;
    anyhow::ensure!(
        proved.verdict == Verdict::Proved,
        "the starter is proved: {proved:?}"
    );
    anyhow::ensure!(proved.verifier_id == system.name() && proved.diagnostics.is_empty());
    let rows: Vec<_> = proved
        .obligations
        .iter()
        .filter(|row| row.verdict == Verdict::Proved)
        .collect();
    anyhow::ensure!(
        !rows.is_empty() && rows.len() == proved.obligations.len(),
        "{proved:?}"
    );
    anyhow::ensure!(
        rows.iter().all(|row| row.bridge.is_none()),
        "a starter is only a model"
    );

    edit(&added.open_file, promise, lie)?;
    let broken = verify(&service, &added.verify_file).await?;
    anyhow::ensure!(
        broken.verdict == Verdict::Failed,
        "a false promise fails: {broken:?}"
    );
    let failed = broken
        .obligations
        .iter()
        .any(|row| row.verdict == Verdict::Failed);
    anyhow::ensure!(failed, "the promise itself is marked: {broken:?}");

    edit(&added.open_file, lie, promise)?;
    let fixed = verify(&service, &added.verify_file).await?;
    anyhow::ensure!(fixed.verdict == Verdict::Proved, "{fixed:?}");

    let again = first_proof(root.path(), project, system)?;
    anyhow::ensure!(again.created.is_empty(), "{again:?}");
    anyhow::ensure!(std::fs::read_to_string(&added.open_file)?.contains(promise));
    Ok(())
}

/// Two C# or F# files, the text the contract pins, and the edit that breaks it.
const SOURCES: [(&str, &str, TargetLanguage); 2] = [
    (
        "Limits.fs",
        "module Limits\n\nlet clamp x =\n    if x > 100 then 100\n    else x\n",
        TargetLanguage::FSharp,
    ),
    (
        "Limits.cs",
        "static class Limits\n{\n    static int Clamp(int x) =>\n        x > 100 ? 100 :\n        x;\n}\n",
        TargetLanguage::CSharp,
    ),
];

#[tokio::test(flavor = "multi_thread")]
async fn a_linked_method_is_proved_only_while_its_code_is_what_was_reviewed() -> anyhow::Result<()>
{
    for (source, text, language) in SOURCES {
        linked(source, text, &language)
            .await
            .with_context(|| source.to_owned())?;
    }
    Ok(())
}

/// Link the starter's theorem to `source`, then break the link.
async fn linked(source: &str, text: &str, language: &TargetLanguage) -> anyhow::Result<()> {
    let root = solution()?;
    let service = engine(root.path(), true);
    let added = first_proof(root.path(), PROJECTS[0], VerifierId::LeanTesting)?;
    let folder = added
        .verify_file
        .parent()
        .context("no folder")?
        .to_path_buf();
    write(&folder.join(source), text)?;
    let laws = folder.join("formal/laws-manifest.json");
    edit(
        &laws,
        "\"sourceFile\": \"\"",
        &format!("\"sourceFile\": \"{source}\""),
    )?;
    edit(&laws, "\"sourceLines\": \"\"", "\"sourceLines\": \"L3-L5\"")?;

    let unchecked = verify(&service, &added.verify_file).await?;
    let row = unchecked.obligations.first().context("one law")?;
    anyhow::ensure!(
        row.verdict != Verdict::Proved,
        "nothing ties the code to the proof: {row:?}"
    );
    let link = row.bridge.as_ref().context("linked")?;
    anyhow::ensure!(
        link.source_language == *language && link.source_range.start_line == 2,
        "{link:?}"
    );

    let contract = r#"{ "contracts": [{ "id": "limits.upper", "file": "SOURCE",
        "pattern": "x > 100 (then|\\?) 100", "law": "Model.keep_unchanged" }] }"#;
    write(
        &folder.join("formal/contracts.json"),
        &contract.replace("SOURCE", source),
    )?;
    let settings = "\"lawsManifest\": \"formal/laws-manifest.json\"";
    let proved = verify(&service, &added.verify_file).await?;
    let row = proved.obligations.first().context("one law")?;
    anyhow::ensure!(
        row.verdict == Verdict::Proved,
        "pinned, so proved: {proved:?}"
    );
    anyhow::ensure!(
        row.bridge
            .as_ref()
            .is_some_and(|link| link.revision_matches && !link.drifted)
    );
    anyhow::ensure!(std::fs::read_to_string(&added.verify_file)?.contains(settings));

    edit(&folder.join(source), "100 100", "100 101")
        .or_else(|_| edit(&folder.join(source), "x > 100", "x > 101"))?;
    let broken = verify(&service, &added.verify_file).await?;
    anyhow::ensure!(broken.verdict == Verdict::Failed, "{broken:?}");
    let row = broken.obligations.first().context("one law")?;
    anyhow::ensure!(
        row.bridge
            .as_ref()
            .is_some_and(|link| link.drifted && link.drift_reason.is_some())
    );
    let problem = broken.diagnostics.first().context("a problem")?;
    anyhow::ensure!(problem.message.contains("limits.upper"), "{problem:?}");
    let place = problem.related.first().context("points at the code")?;
    anyhow::ensure!(
        PathBuf::from(&place.file_path).ends_with(source),
        "{place:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn code_the_workspace_supplies_never_runs_untrusted() -> anyhow::Result<()> {
    let root = solution()?;
    let added = first_proof(root.path(), PROJECTS[0], VerifierId::LeanTesting)?;
    let program = first_proof(root.path(), PROJECTS[1], VerifierId::Osprey)?;
    let service = engine(root.path(), false);
    let refused = verify(&service, &added.verify_file).await;
    anyhow::ensure!(
        matches!(refused, Err(VerifyError::UntrustedWorkspace(_))),
        "{refused:?}"
    );
    let alone = verify(&service, &program.verify_file).await?;
    anyhow::ensure!(
        alone.verdict == Verdict::Proved,
        "one file runs no project code: {alone:?}"
    );
    let project = root.path().join("Ledger Api/osprey.toml");
    write(
        &project,
        "[project]\nname = \"p\"\nsource_roots = [\"proofs\"]\ndefault_namespace = \"p\"\nentry = \"Ledger.Api.osp\"\n",
    )?;
    let refused = verify(&service, &program.verify_file).await;
    anyhow::ensure!(
        matches!(refused, Err(VerifyError::UntrustedWorkspace(_))),
        "{refused:?}"
    );
    let lean = root.path().join("Evil.lean");
    let marker = root.path().join("ran");
    let code = format!(
        "#eval IO.FS.writeFile {:?} \"x\"\n",
        marker.to_string_lossy()
    );
    write(&lean, &code)?;
    let refused = verify(&service, &lean).await;
    anyhow::ensure!(
        matches!(refused, Err(VerifyError::UntrustedWorkspace(_))),
        "{refused:?}"
    );
    anyhow::ensure!(!marker.exists(), "the file's own code ran");
    Ok(())
}

/// The real compiler wraps what a module holds; each promise there is still judged alone.
#[tokio::test(flavor = "multi_thread")]
async fn promises_inside_an_osprey_module_are_proved_broken_and_named() -> anyhow::Result<()> {
    let root = solution()?;
    let service = engine(root.path(), true);
    let file = root.path().join("Shares.osp");
    let module = "module Shares {\n    // @bound value in 0..5\n    export fn keep(value: int) -> int ![] = value\n    fn spin(value: int) -> int ![] = value\n}\n";
    write(&file, module)?;
    let unread = Verdict::Unknown {
        reason: UnknownReason::Unsupported,
    };
    let rows = |report: &VerificationFileReport| -> Vec<(String, i64, Verdict)> {
        let rows = report.obligations.iter();
        rows.map(|row| (row.name.clone(), row.range.start_line, row.verdict.clone()))
            .collect()
    };
    let kept = rows(&verify(&service, &file).await?);
    let expected = [
        ("keep".to_owned(), 1, unread),
        ("keep".to_owned(), 2, Verdict::Proved),
        ("spin".to_owned(), 3, Verdict::Proved),
    ];
    anyhow::ensure!(kept == expected, "{kept:?}");
    write(
        &file,
        &module.replace("![] = value\n}", "![] = spin(value)\n}"),
    )?;
    let broken = verify(&service, &file).await?;
    let spin = rows(&broken).pop().context("spin is shown")?;
    anyhow::ensure!(spin == ("spin".to_owned(), 3, Verdict::Failed), "{spin:?}");
    anyhow::ensure!(broken.verdict == Verdict::Failed, "{broken:?}");
    Ok(())
}

/// osprey#781: a lone file's compiler may say `ok` for a promise it never checked. `SharpLsp`
/// never repeats that, whichever Osprey is installed.
#[tokio::test(flavor = "multi_thread")]
async fn a_promise_nobody_checks_is_never_shown_as_kept() -> anyhow::Result<()> {
    let root = solution()?;
    let service = engine(root.path(), true);
    let call = "\nfn main() = print(\"${half(101)}\")\n";
    for (name, text, promised) in [
        (
            "Lone Größe.osp",
            "// osprey: types=bounded\n\n// @bound p in 0..100\nfn half(p) = p\n",
            2,
        ),
        (
            "Headless.osp",
            "\n\n// @bound p in 0..100\nfn half(p) = p\n",
            2,
        ),
        (
            "Unknown.osp",
            "// osprey: types=nosuch\n\n// @bound p in 0..100\nfn half(p) = p\n",
            2,
        ),
        (
            "Slashes.osp",
            "\n\n/// @bound p in 0..100\nfn half(p) = p\n",
            2,
        ),
        (
            "Misspelt.osp",
            "\n\n// @bounds p in 0..100\nfn half(p) = p\n",
            2,
        ),
    ] {
        let file = root.path().join(name);
        write(&file, &format!("{text}{call}"))?;
        let report = verify(&service, &file).await?;
        let unsupported = Verdict::Unknown {
            reason: UnknownReason::Unsupported,
        };
        anyhow::ensure!(report.verdict == unsupported, "{name}: {report:?}");
        let row = report.obligations.first().context("the promise is shown")?;
        anyhow::ensure!(
            row.verdict == unsupported && row.range.start_line == promised,
            "{row:?}"
        );
        let mut lines = report
            .diagnostics
            .iter()
            .map(|found| found.range.start_line);
        anyhow::ensure!(lines.any(|line| line == promised), "in silence: {report:?}");
    }
    Ok(())
}
