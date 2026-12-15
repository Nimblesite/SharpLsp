//! The slow-request watch never changes an answer, only reports its delay. [SIDECAR-IPC-TIMEOUT]
use std::time::Duration;

use anyhow::{Result, ensure};

use super::observed;

#[test]
fn a_prompt_and_a_slow_answer_pass_through_unchanged() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()?;
    for (delay, after) in [(0, 10), (5, 10), (10, 5), (30, 1)] {
        let answer = runtime.block_on(observed(
            "F# (FCS)",
            "workspace/diagnostics",
            Duration::from_millis(after),
            async move {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                delay * 3
            },
        ));
        ensure!(
            answer == delay * 3,
            "delay {delay}ms after {after}ms: answer {answer}"
        );
    }
    let failed: Result<u8, &str> = runtime.block_on(observed(
        "C# (Roslyn)",
        "textDocument/hover",
        Duration::from_millis(1),
        async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Err("refused")
        },
    ));
    ensure!(
        failed == Err("refused"),
        "an error passes through unchanged"
    );
    Ok(())
}
