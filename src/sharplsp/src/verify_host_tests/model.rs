//! Holds what the mount publishes to the pushes `src/proofs/VerifierVerdicts.lean` proves.
//! Tests [VERIFY-ARCHITECTURE-LSP], [VERIFY-PROOFS].

use lspkit_server::verify::wire::DiagnosticSeverityKind;

use super::*;

impl VerifyHost {
    /// What the engine runs under now.
    pub(crate) fn engine(&self) -> VerifyConfig {
        self.service.context().config
    }
}

/// A report on the one proof `file`, with a problem for every letter of `problems`.
fn report(file: &str, problems: &str) -> anyhow::Result<VerificationWorkspaceReport> {
    let place = json!({ "start_line": 0, "start_col": 0, "end_line": 0, "end_col": 1 });
    let problems = problems.chars().map(|problem| {
        json!({
            "message": problem, "severity": DiagnosticSeverityKind::Error, "code": null, "range": place, "related": [],
        })
    });
    let mut checked = serde_json::to_value(lspkit_server::verify::adapters::current_file_report(
        file,
        "muro",
        Verdict::Failed,
        1,
        Vec::new(),
        Vec::new(),
    ))?;
    checked["diagnostics"] = json!(problems.collect::<Vec<_>>());
    Ok(serde_json::from_value(json!({
        "generation": 1, "verdict": Verdict::Failed, "freshness": Freshness::Current,
        "proved_count": 0, "failed_count": 1, "unknown_count": 0, "stale_count": 0,
        "files": [checked], "coverage": [],
    }))?)
}

/// `VerifierVerdicts.push_shows_latest`, on the shipped events: the editor is sent a file's
/// problems when they changed and only then, and shows the latest ones either way.
#[test]
fn an_editor_shows_the_problems_it_is_proved_to() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("Ledger.muro");
    let file = file.to_str().context("a UTF-8 folder")?;
    for row in crate::verifiers::proved("pushes", 16)? {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let events = Events {
            host: trusted_host(),
            sender,
            folder: None,
        };
        let publications = || {
            let sent = receiver.try_iter().filter_map(|message| match message {
                Message::Notification(notice)
                    if notice.method == "textDocument/publishDiagnostics" =>
                {
                    let problems = notice.params["diagnostics"].as_array()?.clone();
                    let letters = problems
                        .iter()
                        .filter_map(|problem| problem["message"].as_str());
                    Some(letters.collect::<String>())
                }
                _ => None,
            });
            sent.collect::<Vec<_>>()
        };
        let text = |field: &str| row[field].as_str().unwrap_or_default().to_owned();
        events.on_state_changed(&report(file, &text("before"))?);
        let shown = publications().pop().unwrap_or_default();
        anyhow::ensure!(shown == text("before"), "{row}: {shown} is shown first");
        events.on_state_changed(&report(file, &text("now"))?);
        let sent = publications();
        anyhow::ensure!(row["sent"] == !sent.is_empty(), "{row}: {sent:?} was sent");
        let shown = sent.last().unwrap_or(&shown);
        anyhow::ensure!(*shown == text("shown"), "{row}: {shown} is shown");
    }
    Ok(())
}
