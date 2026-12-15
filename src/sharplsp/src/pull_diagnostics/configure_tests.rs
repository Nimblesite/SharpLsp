//! A diagnostic policy change reaches every compiler without waiting on the
//! slowest: a compiler busy with a long solution load never holds the session
//! every pull needs, nor the change that the other compiler already applied.
//! [DIAG-CONFIG] [DIAG-ANALYSIS-CANCELLATION] (#723)
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, ensure};

use super::*;
use crate::sidecar::fake_compiler::{Answers, Fake, answering, empty};
use crate::tree_sitter_parse::LangId;

/// Long enough that a configure waiting on the held compiler is unmistakable.
const HELD: Duration = Duration::from_secs(4);
/// What a configure that never waits on a busy compiler fits comfortably inside.
const PROMPT: Duration = Duration::from_millis(1500);

/// A latch the held compiler waits on before it answers `diagnostics/configure`.
#[derive(Clone, Default)]
struct Latch(Arc<(Mutex<bool>, Condvar)>);

impl Latch {
    fn release(&self) -> Result<()> {
        let (open, wake) = &*self.0;
        *open
            .lock()
            .map_err(|error| anyhow!("latch poisoned: {error}"))? = true;
        wake.notify_all();
        Ok(())
    }

    /// Block until released or `HELD` passes, as a compiler busy loading does.
    fn wait(&self) {
        let (open, wake) = &*self.0;
        if let Ok(guard) = open.lock() {
            drop(wake.wait_timeout_while(guard, HELD, |open| !*open));
        }
    }
}

/// A compiler that answers everything, but sits on each policy change until `latch` opens.
fn busy_loading(latch: Latch) -> Answers {
    Arc::new(move |method, _| {
        if method == "diagnostics/configure" {
            latch.wait();
        }
        empty()
    })
}

/// The `(analyzers, _, restore, …)` policy a compiler was last configured with after `mark`.
fn last_policy(compiler: &Fake, mark: usize) -> Result<Option<(bool, bool)>> {
    compiler
        .since(mark, "diagnostics/configure")?
        .last()
        .map(|payload| {
            let (analyzers, _, restore, _, _) =
                rmp_serde::from_slice::<(bool, bool, bool, u64, Vec<String>)>(payload)?;
            Ok((analyzers, restore))
        })
        .transpose()
}

/// Poll until `compiler` was configured with `policy` after `mark`, or `within` passes.
fn configured_within(
    compiler: &Fake,
    mark: usize,
    policy: (bool, bool),
    within: Duration,
) -> Result<bool> {
    let deadline = Instant::now() + within;
    loop {
        if last_policy(compiler, mark)? == Some(policy) {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Apply `config` off the test thread, reporting how long the change held its caller.
fn configure_timed(
    host: &Host,
    config: DiagnosticsConfig,
) -> std::thread::JoinHandle<Result<Duration>> {
    let host = host.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        configure(&host, &config)?;
        Ok(started.elapsed())
    })
}

fn joined(handle: std::thread::JoinHandle<Result<Duration>>) -> Result<Duration> {
    handle
        .join()
        .map_err(|_panic| anyhow!("configure thread panicked"))?
}

/// A policy flip, as the editor's settings change sends it.
fn flipped(host: &Host, live: bool) -> DiagnosticsConfig {
    DiagnosticsConfig {
        analyzers_enabled: live,
        auto_restore_on_open: live,
        ..configuration(host)
    }
}

/// [DIAG-CONFIG] #723: on Windows CI the F# compiler spent 65 s opening a solution
/// the editor had already left; a severity change sent it the new policy while
/// holding the diagnostics session, so every C# pull hung behind F# and the
/// policy suite timed out. The change now returns at once, the session stays
/// free, C# applies it immediately and F# applies the LATEST policy once free.
#[test]
fn a_compiler_busy_loading_never_holds_a_policy_change_or_the_pulls() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    let latch = Latch::default();
    let csharp = Fake::connect(host, &runtime, answering(empty()));
    let fsharp = Fake::connect_as(host, &runtime, LangId::FSharp, busy_loading(latch.clone()));
    shutdown(host);
    let capabilities: lsp_types::ClientCapabilities =
        serde_json::from_value(serde_json::json!({"textDocument":{"diagnostic":{}}}))?;
    let (sender, _receiver) = crossbeam_channel::unbounded();
    initialize(
        host,
        &capabilities,
        &DiagnosticsConfig::default(),
        &runtime,
        [Some(&csharp.manager), Some(&fsharp.manager)],
        sender,
    )?;
    let (cs_mark, fs_mark) = (csharp.mark()?, fsharp.mark()?);

    // Three settings changes in a row while F# is busy: off, on, off.
    for live in [false, true, false] {
        let held = joined(configure_timed(host, flipped(host, live)))?;
        ensure!(
            held < PROMPT,
            "a policy change must not wait on a busy compiler (live={live}): held {held:?}"
        );
        ensure!(
            configuration(host).analyzers_enabled == live
                && configuration(host).auto_restore_on_open == live,
            "the host applies the policy at once (live={live})"
        );
        let started = Instant::now();
        let _store = store(host)?;
        ensure!(
            started.elapsed() < Duration::from_millis(200),
            "pulls reach the diagnostics session while F# is busy (live={live})"
        );
        ensure!(
            configured_within(&csharp, cs_mark, (live, live), PROMPT)?,
            "C# applies policy live={live} without waiting on F#: {:?}",
            last_policy(&csharp, cs_mark)?
        );
    }
    ensure!(
        last_policy(&csharp, cs_mark)? == Some((false, false)),
        "C# ends on the latest policy"
    );

    latch.release()?;
    ensure!(
        configured_within(&fsharp, fs_mark, (false, false), HELD)?,
        "once free, F# is configured, and with the LATEST policy: {:?}",
        last_policy(&fsharp, fs_mark)?
    );
    std::thread::sleep(Duration::from_millis(200));
    ensure!(
        last_policy(&fsharp, fs_mark)? == Some((false, false)),
        "no stale policy reaches F# after the latest one"
    );
    let cs_after = csharp.since(cs_mark, "diagnostics/configure")?.len();
    ensure!(
        cs_after >= 3,
        "every change reached C#: {cs_after} configures"
    );
    shutdown(host);
    Ok(())
}
