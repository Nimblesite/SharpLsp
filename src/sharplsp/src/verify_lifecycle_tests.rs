//! A result never outlives what it rests on, for a system the host has never heard of.
//! Tests [VERIFY-INVARIANTS-SOUNDNESS], [VERIFY-GENERIC-OPEN], [VERIFY-ARCHITECTURE-LSP].

use anyhow::Context as _;
use lspkit_server::verify::wire::Freshness;
use serde_json::{Value, json};

use super::*;
use crate::config_verify::VerifyConfig;

#[path = "verify_lifecycle_tests/bench.rs"]
mod bench;

use bench::*;

#[test]
fn an_edit_retires_exactly_the_proofs_about_it_and_a_save_checks_them_again() -> anyhow::Result<()>
{
    for link in [false, true] {
        let mut bench = Bench::new(&VerifyConfig::default(), link)?;
        for (proof, source) in PROOFS {
            for edited in [source, proof].into_iter().filter(|file| !file.is_empty()) {
                bench.tell("didChange", edited)?;
                bench.tell("didChange", edited)?;
                anyhow::ensure!(
                    bench.retired() == [proof],
                    "{edited}: {:?}",
                    bench.retired()
                );
                anyhow::ensure!(bench.zeno.checks.get().is_empty(), "typing runs nothing");
                bench.tell("didSave", edited)?;
                anyhow::ensure!(bench.settled()? == [proof], "{edited}");
            }
        }
        bench.tell("didChange", "Unrelated.fs")?;
        bench.tell("didSave", "Unrelated.cs")?;
        anyhow::ensure!(bench.retired().is_empty() && bench.settled()?.is_empty());
    }
    Ok(())
}

#[test]
fn checking_on_save_can_be_turned_off_and_retiring_cannot() -> anyhow::Result<()> {
    let config = VerifyConfig {
        verify_on_save: false,
        ..VerifyConfig::default()
    };
    let mut bench = Bench::new(&config, false)?;
    bench.tell("didChange", "Ledger.cs")?;
    bench.tell("didSave", "Ledger.cs")?;
    bench.touch(PROOF_FILES_CHANGED, &[("Free.zeno", 2)])?;
    anyhow::ensure!(
        bench.retired() == ["Free.zeno", "Ledger.zeno"],
        "{:?}",
        bench.retired()
    );
    anyhow::ensure!(bench.zeno.checks.get().is_empty());
    bench.host.configure(&VerifyConfig::default(), true);
    bench.tell("didSave", "Ledger.cs")?;
    bench.tell("didSave", "Free.zeno")?;
    anyhow::ensure!(bench.settled()? == ["Free.zeno", "Ledger.zeno"]);
    Ok(())
}

#[test]
fn a_result_says_nothing_about_text_the_disk_does_not_hold() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), false)?;
    bench.open("Ledger.cs", "one\ntwo\n")?;
    retire_unsaved(&bench.host.service, &bench.state, None);
    anyhow::ensure!(bench.retired().is_empty(), "the buffer is what was checked");

    bench.open("Ledger.cs", "one\nunsaved\n")?;
    bench.tell("didSave", "Ledger.zeno")?;
    bench.wait(|| !bench.zeno.checks.get().is_empty() && bench.retired() == ["Ledger.zeno"])?;

    bench.open("Free.zeno", "\nunsaved\n")?;
    let checked = PathBuf::from(
        &bench
            .host
            .service
            .workspace_report()
            .files
            .first()
            .context("a report")?
            .file_path,
    );
    anyhow::ensure!(checked.ends_with("Free.zeno"), "{checked:?}");
    retire_unsaved(&bench.host.service, &bench.state, Some(&checked));
    anyhow::ensure!(
        bench.retired() == ["Ledger.zeno"],
        "its buffer is what was checked"
    );
    retire_unsaved(&bench.host.service, &bench.state, None);
    anyhow::ensure!(bench.retired() == ["Free.zeno", "Ledger.zeno"]);
    Ok(())
}

#[test]
fn closing_keeps_results_unless_it_throws_edits_away() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), false)?;
    bench.open("Größe.fs", "one\ntwo\n")?;
    bench.tell("didClose", "Größe.fs")?;
    bench.tell("didClose", "Free.zeno")?;
    anyhow::ensure!(bench.retired().is_empty() && bench.sent.try_iter().next().is_none());

    bench.open("Größe.fs", "one\nunsaved\n")?;
    bench.tell("didClose", "Größe.fs")?;
    anyhow::ensure!(bench.retired() == ["Größe.zeno"], "{:?}", bench.retired());
    Ok(())
}

#[test]
fn changes_outside_the_editor_count_and_an_open_file_answers_for_itself() -> anyhow::Result<()> {
    for method in ["workspace/didChangeWatchedFiles", PROOF_FILES_CHANGED] {
        let mut bench = Bench::new(&VerifyConfig::default(), true)?;
        bench.touch(
            method,
            &[("Größe.fs", 2), ("Ledger.cs", 1), ("Größe.fs", 2)],
        )?;
        anyhow::ensure!(
            bench.settled()? == ["Größe.zeno", "Ledger.zeno"],
            "{method}"
        );

        bench.open("Ledger.cs", "one\ntwo\n")?;
        bench.touch(method, &[("Ledger.cs", 2), ("Unrelated.fs", 2)])?;
        anyhow::ensure!(bench.retired().is_empty() && bench.settled()?.is_empty());

        std::fs::remove_file(bench.root.join("Free.zeno"))?;
        bench.touch(method, &[("Free.zeno", 3), ("Free.zeno", 3)])?;
        let left = bench.shown(|_| true);
        anyhow::ensure!(left == ["Größe.zeno", "Ledger.zeno"], "{left:?}");
        let cleared = bench.sent.try_iter().filter(clears).count();
        anyhow::ensure!(cleared == 1, "cleared {cleared} times");

        for malformed in [
            Value::Null,
            json!({}),
            json!({ "changes": 7 }),
            json!({ "changes": [{ "uri": "untitled:x", "type": 2 }] }),
        ] {
            let notice = Notification::new(method.to_owned(), malformed);
            bench.host.observe(&notice, &bench.runtime, &bench.sender);
        }
        anyhow::ensure!(bench.retired().is_empty() && bench.sent.try_iter().next().is_none());
    }
    Ok(())
}

/// Whether `message` clears a file's problems.
fn clears(message: &Message) -> bool {
    matches!(message, Message::Notification(notice)
        if notice.method == "textDocument/publishDiagnostics" && notice.params["diagnostics"] == json!([]))
}

#[test]
fn the_watcher_reports_what_shown_proofs_rest_on_and_nothing_else() -> anyhow::Result<()> {
    let bench = Bench::new(&VerifyConfig::default(), false)?;
    let seen = |file: &str, typ| {
        let changes = proof_changes(&bench.state, &bench.root.join(file), typ);
        let named = changes.into_iter().map(|(path, typ)| {
            (
                paths::file_name_of(&path).unwrap_or_default().to_owned(),
                typ,
            )
        });
        named.collect::<Vec<_>>()
    };
    std::fs::write(bench.root.join("notes.txt"), "")?;
    anyhow::ensure!(seen("notes.txt", 2).is_empty() && seen("gone.txt", 3).is_empty());
    anyhow::ensure!(seen("Free.zeno", 2) == [("Free.zeno".to_owned(), 2)]);
    anyhow::ensure!(seen("Ledger.cs", 1) == [("Ledger.cs".to_owned(), 1)]);
    std::fs::remove_file(bench.root.join("Ledger.cs"))?;
    anyhow::ensure!(
        seen("Ledger.cs", 2) == [("Ledger.cs".to_owned(), 3)],
        "a rename away is a change"
    );
    std::fs::remove_dir_all(&bench.root)?;
    let all = proof_changes(&bench.state, &bench.root, 2);
    anyhow::ensure!(
        all.len() == PROOFS.len(),
        "a folder takes its proofs with it: {all:?}"
    );
    anyhow::ensure!(
        proof_changes(&Host::default(), &bench.root, 3).is_empty(),
        "nothing shown"
    );
    Ok(())
}

/// `VerifierVerdicts.start_exclusive` and `start_loses_nothing`, on the shipped scheduler.
#[test]
fn fast_saves_replace_the_check_they_outdate_and_lose_no_file() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), false)?;
    let _ = bench.zeno.stuck.set(true);
    let _ = bench.zeno.running.set((0, 0));
    for save in 1..=10 {
        bench.tell("didSave", "Ledger.zeno")?;
        bench
            .wait(|| bench.zeno.checks.read(Vec::len) >= save && bench.zeno.running.get().0 == 1)?;
    }
    anyhow::ensure!(
        bench.zeno.running.get().1 <= 2,
        "the outdated check is killed: {:?}",
        bench.zeno.running.get()
    );

    // One change outdates it again and brings two more files along.
    bench.touch(
        PROOF_FILES_CHANGED,
        &[("Größe.fs", 2), ("Ledger.cs", 2), ("Free.zeno", 2)],
    )?;
    bench.wait(|| bench.zeno.running.get().0 == 1)?;
    let _checks = bench.zeno.checks.set(Vec::new());
    bench.tell("didSave", "Größe.zeno")?;
    let _ = bench.zeno.stuck.set(false);
    bench.wait(|| bench.retired().is_empty() && bench.zeno.running.get().0 == 0)?;
    let all = ["Free.zeno", "Größe.zeno", "Ledger.zeno"];
    anyhow::ensure!(bench.shown(|freshness| *freshness == Freshness::Current) == all);
    Ok(())
}

#[test]
fn an_editor_that_opened_a_link_is_told_about_the_files_it_knows() -> anyhow::Result<()> {
    let mut bench = Bench::new(&VerifyConfig::default(), true)?;
    bench.tell("didChange", "Größe.fs")?;
    let told = bench.sent.try_iter().find_map(|message| match message {
        Message::Notification(notice) if notice.method.ends_with("stateChanged") => {
            Some(notice.params)
        }
        _ => None,
    });
    let told = told.context("the edit is announced")?;
    let files = told["files"].as_array().context("files")?;
    anyhow::ensure!(files.len() == PROOFS.len(), "{told}");
    let folder = bench.root.to_string_lossy();
    for file in files {
        let row = &file["obligations"][0];
        let mut named = vec![&file["file_path"], &row["file_path"]];
        named.extend(row["bridge"].get("source_file"));
        named.extend(row["bridge"].get("proof_file"));
        for path in named {
            let path = path.as_str().context("a path")?;
            anyhow::ensure!(path.starts_with(&*folder), "{path} is not under {folder}");
            anyhow::ensure!(Path::new(path).is_file(), "{path}");
        }
    }
    Ok(())
}
