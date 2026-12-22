//! Holds the shipped rules to the table `src/proofs/ToolInstall.lean` proves.
//! Tests [VERIFY-INSTALL-RULES], [VERIFY-PROOFS].

use serde_json::Value;

use super::*;

/// The proved table.
const PROVED: &str = include_str!("../../../../../docs/models/tool-install-conformance.json");

#[test]
fn every_combination_of_facts_takes_the_proved_step() -> anyhow::Result<()> {
    let rows: Vec<Value> = serde_json::from_str(PROVED)?;
    anyhow::ensure!(rows.len() == 64, "every combination of six facts");
    for row in rows {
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
