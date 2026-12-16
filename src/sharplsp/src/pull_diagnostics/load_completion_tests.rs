//! Pull-session lifecycle and load completion. [DIAG-ARCHITECTURE-SALSA]
use super::*;
use anyhow::{anyhow, ensure};
use std::time::{Duration, Instant};

/// [DIAG-ARCHITECTURE-SALSA] A stopped connection can establish a fresh session.
#[test]
fn diagnostics_session_reinitializes_after_shutdown() -> Result<()> {
    let host = &Host::default();
    shutdown(host);
    let runtime = tokio::runtime::Runtime::new()?;
    let (sender, _receiver) = crossbeam_channel::unbounded();
    let capabilities = ClientCapabilities::default();
    let config = DiagnosticsConfig::default();
    initialize(
        host,
        &capabilities,
        &config,
        &runtime,
        [None, None],
        sender.clone(),
    )?;
    shutdown(host);
    initialize(host, &capabilities, &config, &runtime, [None, None], sender)?;
    ensure!(
        store(host).is_ok(),
        "replacement connection owns a usable store"
    );
    shutdown(host);
    Ok(())
}

/// [DIAG-ARCHITECTURE-SALSA] Shutdown cannot leak the old connection's mode or loads.
#[test]
fn diagnostics_shutdown_clears_connection_state() -> Result<()> {
    let host = &Host::default();
    shutdown(host);
    let runtime = tokio::runtime::Runtime::new()?;
    let (sender, _receiver) = crossbeam_channel::unbounded();
    let capabilities: ClientCapabilities =
        serde_json::from_value(serde_json::json!({"textDocument":{"diagnostic":{}}}))?;
    let config = DiagnosticsConfig::default();
    initialize(host, &capabilities, &config, &runtime, [None, None], sender)?;
    load_started(host);
    ensure!(
        is_pull(host),
        "the first connection negotiated pull diagnostics"
    );
    shutdown(host);
    ensure!(
        !loading(host),
        "stopped compiler loads cannot outlive the connection"
    );
    ensure!(
        !is_pull(host),
        "the old connection's pull mode is discarded"
    );
    ensure!(
        configuration(host) == DiagnosticsConfig::default(),
        "stopped state uses default policy"
    );
    Ok(())
}

/// [DIAG-TRUTH-GUARANTEES] #561: a held session cannot stall Tokio's timer worker.
#[test]
fn load_completion_does_not_block_a_tokio_worker() -> Result<()> {
    let host = &Host::default();
    let held = host.clone();
    let (locked, ready) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || -> Result<()> {
        held.pull.session.read(|_session| {
            locked.send(())?;
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        })
    });
    ready.recv()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let elapsed = runtime.block_on(async {
        load_started(host);
        let started = Instant::now();
        let loading = host.clone();
        let completion = tokio::spawn(async move { load_finished(&loading).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let elapsed = started.elapsed();
        completion.await.map(|()| elapsed)
    })?;
    holder
        .join()
        .map_err(|panic| anyhow!("test holder panicked: {panic:?}"))??;
    ensure!(
        elapsed < Duration::from_millis(100),
        "Tokio timer stalled for {elapsed:?}"
    );
    Ok(())
}
