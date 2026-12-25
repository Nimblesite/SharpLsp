//! Holds the scheduler of background checks to the batches `src/proofs/VerifierVerdicts.lean`
//! proves. Tests [VERIFY-ARCHITECTURE-LSP], [VERIFY-PROOFS].

use super::super::VerifyHost;
use super::*;
use crate::config_verify::VerifyConfig;

/// The files of the model, by their numbers.
fn files(batch: &[u8]) -> BTreeSet<PathBuf> {
    batch
        .iter()
        .map(|file| PathBuf::from(format!("{file}.muro")))
        .collect()
}

/// `VerifierVerdicts.start_exclusive` and `start_loses_nothing`, on the shipped scheduler:
/// however saves overlap, the running checks are the proved ones.
#[test]
fn saves_leave_the_running_checks_that_are_proved() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let state = Host::default();
    let (sender, _editor) = crossbeam_channel::unbounded();
    let host = VerifyHost::mount(&state, folder.path(), &VerifyConfig::default(), &sender);
    // Nothing drives this runtime, so no check gets further before the next save.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    for row in crate::verifiers::proved("saves", 125)? {
        let saves: Vec<Vec<u8>> = serde_json::from_value(row["saves"].clone())?;
        let proved: Vec<Vec<u8>> = serde_json::from_value(row["running"].clone())?;
        let mut rechecks = Rechecks::default();
        for save in &saves {
            let files = files(save);
            rechecks.start(files, &host.service, &host.installer, &state, &runtime);
        }
        let running: Vec<_> = rechecks.0.iter().map(|batch| batch.left.get()).collect();
        let proved: Vec<_> = proved.iter().map(|batch| files(batch)).collect();
        anyhow::ensure!(running == proved, "{row}: {running:?}");
    }
    Ok(())
}
