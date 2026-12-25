//! Holds the shipped rules to the table `src/proofs/ToolInstall.lean` proves.
//! Tests [VERIFY-INSTALL-RULES], [VERIFY-PROOFS].

use super::super::tests::proved;
use super::*;

#[test]
fn every_combination_of_facts_takes_the_proved_step() -> anyhow::Result<()> {
    for row in proved("steps", 64)? {
        let fact = |name: &str| row[name] == true;
        let step = decide(Facts {
            configured: fact("configured"),
            found: fact("found"),
            placed: fact("placed"),
            supported: fact("supported"),
            trusted: fact("trusted"),
            enabled: fact("enabled"),
        });
        anyhow::ensure!(row["step"] == format!("{step:?}"), "{row} is not {step:?}");
        anyhow::ensure!(row["offer"] == offer(step), "{row}: {}", offer(step));
    }
    Ok(())
}
