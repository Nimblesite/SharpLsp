//! An analyzer or log-level change never waits for a busy compiler: the caller
//! (the input loop) returns at once, the other compiler applies it at once,
//! and the busy one is told the latest value once it is free.
//! [SHARPLSP-ARCHITECTURE-ROUTING] [SIDECAR-OBSERVABILITY] (#237)
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};

use super::{Setting, push};
use crate::config::{AnalyzersConfig, DiagnosticsConfig};
use crate::host_state::Host;
use crate::sidecar::fake_compiler::{Fake, Faults, answering, empty};
use crate::tree_sitter_parse::LangId;

/// How long a held compiler waits for its release, and a told one may take.
const PATIENCE: Duration = Duration::from_secs(20);
/// What a push that never waits on a busy compiler fits comfortably inside.
const PROMPT: Duration = Duration::from_secs(2);
/// The request the busy compiler holds.
const SLOW: &str = "textDocument/references";
/// The two settings pushes, as the compilers hear them.
const PUSHES: [&str; 2] = ["analyzers/configure", "logging/configure"];

/// What a compiler tells the test: it began [`SLOW`], or it heard a push.
type Heard = mpsc::Receiver<String>;

/// A compiler that reports [`SLOW`] and every push it hears, and holds
/// [`SLOW`] until released.
fn reporting() -> (Faults, Heard, mpsc::Sender<()>) {
    let (tell, heard) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let gate = Mutex::new((tell, released));
    let faults: Faults = Arc::new(move |method, _| {
        if let Ok(gate) = gate.lock() {
            if method == SLOW || PUSHES.contains(&method) {
                let _told = gate.0.send(method.to_owned());
            }
            if method == SLOW {
                let _released = gate.1.recv_timeout(PATIENCE);
            }
        }
        None
    });
    (faults, heard, release)
}

/// Analyzer policies (`dead_code`, `monorepo`) and log levels, in order.
type Told = (Vec<(bool, bool)>, Vec<String>);

/// The analyzer policies and log levels `compiler` was told after `mark`, in order.
fn told(compiler: &Fake, mark: usize) -> Result<Told> {
    let policies = compiler.since(mark, "analyzers/configure")?;
    let levels = compiler.since(mark, "logging/configure")?;
    Ok((
        policies
            .iter()
            .map(|payload| Ok(rmp_serde::from_slice(payload)?))
            .collect::<Result<_>>()?,
        levels
            .iter()
            .map(|payload| Ok(rmp_serde::from_slice(payload)?))
            .collect::<Result<_>>()?,
    ))
}

/// Wait until a compiler has heard `count` pushes.
fn hears(heard: &Heard, count: usize) -> Result<()> {
    for _ in 0..count {
        let method = heard.recv_timeout(PATIENCE).context("a push arrived")?;
        anyhow::ensure!(PUSHES.contains(&method.as_str()), "heard {method}");
    }
    Ok(())
}

/// Change the analyzer policy and the log level as a settings change does.
fn change(host: &Host, dead_code: bool, level: &str) -> Result<Duration> {
    let started = Instant::now();
    let _previous = host.analyzers.set(AnalyzersConfig {
        dead_code,
        monorepo: !dead_code,
    });
    let _reloaded = host.apply_log_level(level);
    push(host, Setting::Analyzers)?;
    push(host, Setting::Logging)?;
    Ok(started.elapsed())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
fn a_busy_compiler_never_holds_a_settings_change_and_ends_on_the_latest() -> Result<()> {
    let host = &Host::default();
    let runtime = tokio::runtime::Runtime::new()?;
    let (busy, fs_heard, release) = reporting();
    let (free, cs_heard, _never) = reporting();
    let csharp = Fake::connect_faulting(host, &runtime, LangId::CSharp, answering(empty()), free);
    let fsharp = Fake::connect_faulting(host, &runtime, LangId::FSharp, answering(empty()), busy);
    super::super::shutdown(host);
    let capabilities = lsp_types::ClientCapabilities::default();
    let (sender, _client) = crossbeam_channel::unbounded();
    let engines = [Some(&csharp.manager), Some(&fsharp.manager)];
    let defaults = DiagnosticsConfig::default();
    super::super::initialize(host, &capabilities, &defaults, &runtime, engines, sender)?;

    let slow = Arc::clone(&fsharp.manager);
    let asking = runtime.spawn(async move { slow.request(SLOW, Vec::new()).await });
    let began = fs_heard.recv_timeout(PATIENCE).context("F# began")?;
    assert_eq!(began, SLOW);
    let (cs_mark, fs_mark) = (csharp.mark()?, fsharp.mark()?);

    // Two settings changes while F# is busy: neither waits for it.
    for (dead_code, level) in [(true, "verbose"), (false, "quiet")] {
        let held = change(host, dead_code, level)?;
        assert!(
            held < PROMPT,
            "the change waited {held:?} for a busy compiler"
        );
        hears(&cs_heard, 2)?;
    }
    let (policies, levels) = told(&csharp, cs_mark)?;
    assert_eq!(
        (policies.last(), levels.last().map(String::as_str)),
        (Some(&(false, true)), Some("Warning")),
        "C# applied every change at once and ends on the latest"
    );
    assert_eq!(
        (policies.len(), levels.len()),
        (2, 2),
        "one push per change"
    );
    assert_eq!(
        told(&fsharp, fs_mark)?,
        (Vec::new(), Vec::new()),
        "the busy compiler heard nothing"
    );

    // F# answers: it is told once per change, and the latest values last.
    release.send(())?;
    let _answered = runtime.block_on(asking)??;
    hears(&fs_heard, 4)?;
    let (policies, levels) = told(&fsharp, fs_mark)?;
    assert_eq!(
        (policies.len(), levels.len()),
        (2, 2),
        "one push per change"
    );
    assert_eq!(
        (policies.last(), levels.last().map(String::as_str)),
        (Some(&(false, true)), Some("Warning")),
        "F# ends on the latest settings: no stale one follows them"
    );
    super::super::shutdown(host);
    Ok(())
}

#[test]
fn a_settings_change_with_no_session_says_so() {
    let host = &Host::default();
    super::super::shutdown(host);
    for setting in [Setting::Analyzers, Setting::Logging] {
        assert!(push(host, setting).is_err(), "{setting:?} has no compilers");
    }
}
