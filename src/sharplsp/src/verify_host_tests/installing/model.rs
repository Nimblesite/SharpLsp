//! Holds what an installation leaves behind to the folders `src/proofs/ToolInstall.lean`
//! proves. Tests [VERIFY-INSTALL-WHOLE], [VERIFY-PROOFS].

use super::*;
use crate::verifiers::install::tests::{proved, words};

/// The version an earlier `SharpLsp` installed.
const BEFORE: &str = "0.9-before";

/// What the server answers so that `sent` arrives in one installation.
fn answers(sent: &str) -> anyhow::Result<Vec<Answer>> {
    Ok(match sent {
        "whole" => vec![Answer::Whole],
        "other" => vec![Answer::Other],
        "cut" => vec![Answer::Cut(3), Answer::Status(404)],
        "nothing" => vec![Answer::Status(404)],
        _ => anyhow::bail!("{sent} is nothing the model sends"),
    })
}

/// The version in place, as the model calls it: nothing else may be in the folder.
fn placed(bench: &Bench) -> String {
    let kept: Vec<String> = bench.kept().into_iter().collect();
    match kept.as_slice() {
        [] => "nothing".to_owned(),
        [version] if version == BEFORE => "before".to_owned(),
        [version] if version.starts_with("1.0-") => "pinned".to_owned(),
        _ => format!("{kept:?}"),
    }
}

/// `ToolInstall.placed_is_pinned` and `retry_works`, on the shipped installer: whatever
/// arrives, the tool in place is the one from before or the pinned one, and nothing unfinished
/// stays beside it.
#[test]
fn every_installation_leaves_the_folder_that_is_proved() -> anyhow::Result<()> {
    for row in proved("folders", 40)? {
        let sent = words(&row["sent"]);
        let script: Vec<Vec<Answer>> = sent
            .iter()
            .map(|sent| answers(sent))
            .collect::<Result<_, _>>()?;
        let mut bench = Bench::new(&script.concat())?;
        let mut after = Vec::new();
        if row["placed"][0] == "before" {
            let tools = bench.disk.path().join("data").join("tools").join("muro");
            std::fs::create_dir_all(tools.join(BEFORE))?;
        }
        after.push(placed(&bench));
        for _ in &sent {
            let seen = bench.verify("A.muro")?;
            after.push(placed(&bench));
            let works = after.last().is_some_and(|placed| placed == "pinned");
            anyhow::ensure!(
                (seen.verdict() == "Proved") == works,
                "{row}: {}",
                seen.verdict()
            );
        }
        anyhow::ensure!(row["placed"] == json!(after), "{row}: {after:?}");
    }
    Ok(())
}
