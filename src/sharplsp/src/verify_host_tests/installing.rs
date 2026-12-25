//! A check whose tool is missing, through the host an editor talks to: what is installed,
//! what is said, what is left behind and what happens on the next try.
//! Tests [VERIFY-INSTALL], [VERIFY-INSTALL-RULES], [VERIFY-INSTALL-FAILURES].

use super::*;
use crate::code_actions::progress;
use crate::verifiers::install::tests::server::Answer;

#[path = "installing/bench.rs"]
mod bench;
use bench::Bench;

#[path = "installing/model.rs"]
mod model;

/// The error a failed installation ends in.
fn failed(reason: &str) -> String {
    format!("-32010: Muro could not be installed: {reason}. Verify again to retry.")
}

#[test]
fn a_missing_checker_is_installed_once_and_then_proves() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[])?;
    let hint = "SharpLsp installs Muro 1.0 when it is first needed";
    anyhow::ensure!(bench.offer()? == (false, json!("automatic"), hint.to_owned()));
    anyhow::ensure!(bench.downloads() == 0, "looking installs nothing");
    let seen = bench.verify("A.muro")?;
    anyhow::ensure!(seen.verdict() == "Proved", "{}", seen.verdict());
    anyhow::ensure!(seen.titles == ["Installing Muro 1.0"] && seen.ended == 1);
    anyhow::ensure!(seen.messages.is_empty(), "{:?}", seen.messages);
    anyhow::ensure!(bench.kept().len() == 1, "{:?}", bench.kept());
    let again = bench.verify("B.muro")?;
    anyhow::ensure!(again.verdict() == "Proved" && again.titles.is_empty());
    let (available, install, _) = bench.offer()?;
    anyhow::ensure!(available && install.is_null() && bench.downloads() == 1);
    Ok(())
}

#[test]
fn every_failure_says_why_leaves_nothing_and_can_be_retried() -> anyhow::Result<()> {
    let cases: [(&[Answer], &str); 3] = [
        (&[Answer::Status(404)], "127.0.0.1 answered HTTP 404"),
        (&[Answer::Status(503); 4], "127.0.0.1 answered HTTP 503"),
        (
            &[Answer::Cut(0); 4],
            "the download from 127.0.0.1 stopped before it was complete",
        ),
    ];
    for (script, reason) in cases {
        let mut bench = Bench::new(script)?;
        let seen = bench.verify("A.muro")?;
        anyhow::ensure!(seen.verdict() == failed(reason), "{}", seen.verdict());
        anyhow::ensure!(seen.ended == 1, "the progress ends");
        anyhow::ensure!(seen.messages.is_empty(), "the answer said it already");
        anyhow::ensure!(bench.kept().is_empty(), "{:?}", bench.kept());
        anyhow::ensure!(bench.offer()?.1 == "automatic", "still offered");
        let retried = bench.verify("A.muro")?;
        anyhow::ensure!(retried.verdict() == "Proved", "{}", retried.verdict());
        anyhow::ensure!(bench.downloads() == script.len() + 1);
    }
    Ok(())
}

#[test]
fn a_file_that_is_not_the_pinned_one_is_never_run() -> anyhow::Result<()> {
    let mut bench = Bench::with(&[], "linux-x64", |lock| {
        lock["muro"]["platforms"]["linux-x64"]["sha256"] = json!("0".repeat(64));
    })?;
    let seen = bench.verify("A.muro")?;
    anyhow::ensure!(
        seen.verdict().contains("its SHA-256 differs"),
        "{}",
        seen.verdict()
    );
    anyhow::ensure!(bench.kept().is_empty(), "{:?}", bench.kept());
    anyhow::ensure!(
        !bench.disk.path().join("probes.log").exists(),
        "it never ran"
    );
    Ok(())
}

#[test]
fn an_unreachable_server_is_named() -> anyhow::Result<()> {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let mut bench = Bench::with(&[], "linux-x64", |lock| {
        let url = format!("http://{closed}/muro");
        lock["muro"]["platforms"]["linux-x64"]["url"] = json!(url);
    })?;
    let seen = bench.verify("A.muro")?;
    let said = seen.verdict();
    anyhow::ensure!(said.contains("127.0.0.1 could not be reached"), "{said}");
    anyhow::ensure!(said.ends_with("Verify again to retry."), "{said}");
    anyhow::ensure!(bench.kept().is_empty() && seen.ended == 1);
    Ok(())
}

#[test]
fn the_user_cancels_and_tries_again() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[Answer::Stall])?;
    bench.send("verifyFile", &json!({ "file_path": bench.book("A.muro") }));
    let begun = bench.watch(|seen| !seen.titles.is_empty())?;
    anyhow::ensure!(begun.titles == ["Installing Muro 1.0"]);
    let deadline = std::time::Instant::now() + WAIT;
    while bench.downloads() == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::ensure!(bench.kept().contains(".unfinished"));
    let token = json!({ "token": "sharplsp/progress/1" });
    anyhow::ensure!(progress::cancel(&bench.state, &token));
    let seen = bench.watch(|seen| !seen.answers.is_empty())?;
    anyhow::ensure!(
        seen.verdict() == failed("it was cancelled"),
        "{}",
        seen.verdict()
    );
    anyhow::ensure!(seen.ended == 1 && bench.kept().is_empty());
    // A save is no request to install after all; verifying is.
    let saved = bench.save("A.muro")?;
    anyhow::ensure!(saved.titles.is_empty() && bench.downloads() == 1);
    let retried = bench.verify("A.muro")?;
    anyhow::ensure!(retried.verdict() == "Proved", "{}", retried.verdict());
    Ok(())
}

#[test]
fn checking_everything_installs_once_or_complains_once() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[Answer::Status(404)])?;
    let seen = bench.run("verifyWorkspace", &json!({}))?;
    let complaint =
        "Muro could not be installed: 127.0.0.1 answered HTTP 404. Verify again to retry.";
    anyhow::ensure!(seen.messages == [complaint], "{:?}", seen.messages);
    anyhow::ensure!(bench.downloads() == 1, "three files, one try");
    let seen = bench.run("verifyWorkspace", &json!({}))?;
    anyhow::ensure!(seen.messages.is_empty() && seen.titles.len() == 1);
    let files = seen.result()["files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let proved = files
        .iter()
        .filter(|file| file["verdict"]["kind"] == "Proved");
    anyhow::ensure!(proved.count() == 3, "{files:?}");
    anyhow::ensure!(bench.downloads() == 2);
    Ok(())
}

#[test]
fn saving_installs_too_and_complains_once() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[Answer::Status(404)])?;
    let first = document("textDocument/didSave", &bench.book("A.muro"))?;
    bench.host.observe(&first, &bench.runtime, &bench.sender);
    let seen = bench.watch(|seen| !seen.messages.is_empty())?;
    anyhow::ensure!(seen.messages.len() == 1 && seen.titles.len() == 1);
    let again = bench.save("B.muro")?;
    anyhow::ensure!(again.messages.is_empty(), "{:?}", again.messages);
    anyhow::ensure!(again.titles.is_empty() && bench.downloads() == 1);
    anyhow::ensure!(bench.verify("A.muro")?.verdict() == "Proved");
    Ok(())
}

#[test]
fn two_checks_share_one_download_and_one_may_be_dropped() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[])?;
    for book in ["A.muro", "B.muro", "C.muro"] {
        bench.send("verifyFile", &json!({ "file_path": bench.book(book) }));
    }
    bench.host.cancel(&json!({ "id": 1 }));
    let seen = bench.watch(|seen| seen.answers.len() == 3)?;
    anyhow::ensure!(seen.titles.len() == 1 && bench.downloads() == 1);
    let failed = seen
        .answers
        .iter()
        .filter(|answer| answer.response_result.is_err());
    let failed: Vec<_> = failed.map(|answer| &answer.id).collect();
    anyhow::ensure!(failed == [&RequestId::from(1)], "{failed:?}");
    Ok(())
}

#[test]
fn an_untrusted_workspace_installs_nothing_but_may_use_what_is_there() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[])?;
    bench.settings(false, |_| {});
    let blocked = "installing Muro is blocked in an untrusted workspace";
    let seen = bench.verify("A.muro")?;
    anyhow::ensure!(seen.verdict() == format!("-32015: {blocked}"));
    let all = bench.run("verifyWorkspace", &json!({}))?;
    anyhow::ensure!(all.messages == [blocked], "{:?}", all.messages);
    anyhow::ensure!(bench.offer()?.1 == "manual");
    anyhow::ensure!(bench.downloads() == 0 && bench.kept().is_empty());
    bench.settings(true, |_| {});
    anyhow::ensure!(bench.verify("A.muro")?.verdict() == "Proved");
    // Installed, it is the user's: it may read a book, and still may not write files.
    bench.settings(false, |_| {});
    anyhow::ensure!(bench.verify("B.muro")?.verdict() == "Proved");
    let book = bench.book("B.muro");
    let tests = GenerateTestsParams {
        file_path: book.to_string_lossy().into_owned(),
        target_language: TargetLanguage::FSharp,
        impl_module: None,
        output_path: None,
        verifier_id: None,
    };
    let refused = bench.run("generateTests", &serde_json::to_value(tests)?)?;
    anyhow::ensure!(
        refused.verdict().starts_with("-32015"),
        "{}",
        refused.verdict()
    );
    Ok(())
}

#[test]
fn turned_off_nothing_is_installed_and_the_user_hears_why() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[])?;
    bench.settings(true, |config| config.install_tools = false);
    let seen = bench.verify("A.muro")?;
    let said = seen.verdict();
    anyhow::ensure!(
        said.starts_with("-32012: Muro tool 'Muro' not found"),
        "{said}"
    );
    anyhow::ensure!(said.ends_with("or turn on verify.install_tools"), "{said}");
    let (available, install, hint) = bench.offer()?;
    anyhow::ensure!(
        !available && install == "manual" && hint.starts_with("https://"),
        "{hint}"
    );
    let saved = bench.save("A.muro")?;
    anyhow::ensure!(
        saved.messages.is_empty(),
        "the answer said it: {:?}",
        saved.messages
    );
    anyhow::ensure!(bench.downloads() == 0 && bench.kept().is_empty());
    bench.settings(true, |_| {});
    anyhow::ensure!(bench.verify("A.muro")?.verdict() == "Proved");
    // What is installed keeps working when installing is turned off.
    bench.settings(true, |config| config.install_tools = false);
    anyhow::ensure!(bench.verify("B.muro")?.verdict() == "Proved");
    Ok(())
}

#[test]
fn the_configured_tool_always_wins() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[])?;
    let theirs = refuting_muro(bench.disk.path())?;
    let theirs = theirs.to_string_lossy().into_owned();
    let choose = |path: String| {
        move |config: &mut config_verify::VerifyConfig| {
            drop(config.paths.insert(config_verify::VerifierId::Muro, path));
        }
    };
    bench.settings(true, choose(theirs));
    anyhow::ensure!(bench.verify("A.muro")?.verdict() == "Failed");
    anyhow::ensure!(bench.offer()?.0);
    bench.settings(true, choose("/no/such/muro".to_owned()));
    let seen = bench.verify("A.muro")?;
    let expected =
        "-32012: muro tool '/no/such/muro' not found. Install: correct or clear verify.paths.muro";
    anyhow::ensure!(seen.verdict() == expected, "{}", seen.verdict());
    let all = bench.run("verifyWorkspace", &json!({}))?;
    anyhow::ensure!(all.messages.len() == 1, "{:?}", all.messages);
    anyhow::ensure!(bench.downloads() == 0 && bench.kept().is_empty());
    Ok(())
}

#[test]
fn the_tool_on_the_path_wins() -> anyhow::Result<()> {
    // `sh` stands for the user's own checker: whatever it answers, nothing is installed.
    let mut bench = Bench::with(&[], "linux-x64", |lock| {
        lock["muro"]["executable"] = json!("bin/sh");
    })?;
    let seen = bench.verify("A.muro")?;
    anyhow::ensure!(seen.titles.is_empty() && seen.messages.is_empty());
    anyhow::ensure!(bench.offer()?.1 != "automatic");
    anyhow::ensure!(bench.downloads() == 0 && bench.kept().is_empty());
    Ok(())
}

#[test]
fn a_computer_without_a_build_hears_so_first() -> anyhow::Result<()> {
    let mut bench = Bench::with(&[], "win32-x64", |_| {})?;
    let none = "Muro 1.0 has no build for Windows x64";
    let expected = (false, json!("unsupported"), none.to_owned());
    let offered = bench.offer()?;
    anyhow::ensure!(offered == expected, "{offered:?}");
    let seen = bench.verify("A.muro")?;
    anyhow::ensure!(
        seen.verdict() == format!("-32010: {none}."),
        "{}",
        seen.verdict()
    );
    let all = bench.run("verifyWorkspace", &json!({}))?;
    anyhow::ensure!(all.messages == [format!("{none}.")], "{:?}", all.messages);
    anyhow::ensure!(bench.downloads() == 0 && bench.kept().is_empty());
    Ok(())
}

#[test]
fn a_required_tool_without_a_build_stops_everything() -> anyhow::Result<()> {
    let mut bench = Bench::with(&[], "win32-arm64", |lock| {
        let pin = lock["muro"]["platforms"]["linux-x64"].clone();
        lock["muro"]["url"] = pin["url"].clone();
        lock["muro"]["sha256"] = pin["sha256"].clone();
        lock["muro"]["requires"] = json!(["osprey"]);
        lock["osprey"] = json!({
            "name": "Osprey", "version": "2.0", "kind": "file", "executable": "no-such-osprey",
        });
    })?;
    let none = "Muro needs Osprey, and Osprey 2.0 has no build for Windows arm64";
    anyhow::ensure!(bench.offer()? == (false, json!("unsupported"), none.to_owned()));
    let seen = bench.verify("A.muro")?;
    anyhow::ensure!(
        seen.verdict() == format!("-32010: {none}."),
        "{}",
        seen.verdict()
    );
    anyhow::ensure!(bench.downloads() == 0, "half of what is needed is useless");
    Ok(())
}

#[test]
fn an_editor_that_shows_no_progress_gets_its_check_too() -> anyhow::Result<()> {
    let mut bench = Bench::new(&[])?;
    bench.send("verifyFile", &json!({ "file_path": bench.book("A.muro") }));
    // The request for a progress is never answered.
    let answer = response(&bench.receiver, 1)?;
    let verdict = answer
        .response_result
        .map_err(|error| anyhow::anyhow!(error.message))?;
    anyhow::ensure!(verdict["verdict"]["kind"] == "Proved", "{verdict}");
    anyhow::ensure!(bench.downloads() == 1 && bench.kept().len() == 1);
    Ok(())
}
