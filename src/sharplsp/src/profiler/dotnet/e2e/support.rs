//! The real engine, a real fixture app and the shared service, as the .NET e2e
//! suites drive them. The engine and the fixtures must be built first
//! (`make _prepare-rust-tests`); their absence fails a suite rather than skipping it.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use crate::profiler::dotnet::{DotNetConfig, DotNetRuntime};
use async_trait::async_trait;
use lsp_profiler::wire::methods;
use lsp_profiler::{ProfilerConfig, ProfilerEvents, ProfilerService};
use serde_json::{Value, json};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn built(relative: &str, hint: &str) -> PathBuf {
    let path = repo_root()
        .join(relative)
        .with_extension(std::env::consts::EXE_EXTENSION);
    assert!(
        path.is_file(),
        "{} is missing: run `{hint}` first",
        path.display()
    );
    path
}

/// A fixture app under `tests/fixtures`, killed on drop. Its stdout stays
/// open so a fixture with a line protocol can be driven like a user would.
pub struct Fixture {
    pub child: Child,
    pub pid: u32,
    stdin: Option<ChildStdin>,
    lines: BufReader<ChildStdout>,
}

/// Parse the native apphost's existing readiness handshake.
pub fn ready_pid(lines: &mut BufReader<ChildStdout>) -> u32 {
    let mut line = String::new();
    let _ = lines.read_line(&mut line).expect("READY line");
    line.trim()
        .strip_prefix("READY ")
        .expect("READY <pid>")
        .parse()
        .expect("pid")
}

/// The same real built fixture executable serves interactive and short-lived sessions.
pub fn fixture_executable(name: &str) -> PathBuf {
    built(
        &format!("tests/fixtures/{name}/bin/Release/net8.0/{name}"),
        "make _prepare-rust-tests",
    )
}

impl Fixture {
    /// Start the fixture `name` and wait for its `READY <pid>` line.
    pub fn start(name: &str) -> Self {
        let exe = fixture_executable(name);
        let mut child = Command::new(&exe)
            .current_dir(exe.parent().expect("fixture directory"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("spawn {name}: {error}"));
        let mut lines = BufReader::new(child.stdout.take().expect("fixture stdout"));
        let pid = ready_pid(&mut lines);
        Self {
            pid,
            stdin: Some(child.stdin.take().expect("fixture stdin")),
            lines,
            child,
        }
    }

    /// Send one line command and return the one reply line the fixture writes.
    /// The fixture must answer every command with exactly one line.
    pub fn send(&mut self, command: &str) -> String {
        let stdin = self.stdin.as_mut().expect("fixture stdin is open");
        writeln!(stdin, "{command}").unwrap_or_else(|error| panic!("send {command}: {error}"));
        stdin
            .flush()
            .unwrap_or_else(|error| panic!("flush {command}: {error}"));
        let mut line = String::new();
        let read = self
            .lines
            .read_line(&mut line)
            .unwrap_or_else(|error| panic!("reply to {command}: {error}"));
        assert!(read > 0, "the fixture exited before answering {command}");
        line.trim().to_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            drop(stdin.write_all(b"\n"));
        }
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

#[derive(Debug, Default)]
struct Silent;

#[async_trait]
impl ProfilerEvents for Silent {
    async fn notify(&self, _method: &'static str, _params: Value) {}
}

/// The engine under test: `LSP_PROFILER_DOTNET_ENGINE` when set, the way a
/// consumer points at a released engine asset, else the source build.
pub fn engine() -> PathBuf {
    match std::env::var_os(crate::profiler::dotnet::engine::ENGINE_ENV) {
        Some(released) => PathBuf::from(released),
        None => built(
            "../../target/profiler-engine/lsp-profiler-dotnet-engine",
            "make _prepare-rust-tests",
        ),
    }
}

/// The shared service with only the .NET runtime, writing under `output_dir`.
pub fn service(output_dir: PathBuf) -> ProfilerService {
    let runtime = DotNetRuntime::new(DotNetConfig {
        engine: Some(engine()),
        output_dir: output_dir.clone(),
    });
    let config = ProfilerConfig {
        output_dir,
        ..ProfilerConfig::default()
    };
    ProfilerService::new(vec![Arc::new(runtime)], config, Arc::new(Silent))
}

/// A live fixture paired with its own temporary output directory and service.
pub struct LiveFixture {
    pub fixture: Fixture,
    pub dir: tempfile::TempDir,
    pub service: ProfilerService,
}

impl LiveFixture {
    /// Start `name` beside a fresh temporary output directory and service.
    pub fn start(name: &str) -> Self {
        let fixture = Fixture::start(name);
        let dir = tempfile::tempdir().expect("tempdir");
        let service = service(dir.path().to_path_buf());
        Self {
            fixture,
            dir,
            service,
        }
    }

    /// Start a CPU profiling session on this fixture's PID.
    pub async fn start_cpu(&self) -> Value {
        call(
            &self.service,
            methods::CPU_START,
            json!({ "pid": self.fixture.pid }),
        )
        .await
    }

    /// Start a memory profiling session on this fixture's PID.
    pub async fn start_memory(&self) -> (Value, Value) {
        let started = call(
            &self.service,
            methods::MEMORY_START,
            json!({ "pid": self.fixture.pid }),
        )
        .await;
        let session = json!({ "memory_session_id": started["memory_session_id"] });
        (started, session)
    }

    /// Shut down the service cleanly.
    pub async fn shutdown(self) {
        self.service.shutdown().await;
    }
}

/// Call a wire method as the host does, failing the test on an error.
pub async fn call(service: &ProfilerService, method: &str, params: Value) -> Value {
    crate::profiler::host::answer(service, method, params)
        .await
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

/// [PROF-AGGREGATION-LOGIC] and [PROF-DOTNET-CPU-SYMBOLS]: only a thread
/// executing managed code counts. A fixture's main thread waits on stdin for
/// the whole session, so its entry point is never hot, and the worker's hot
/// function holds most of the share. Counting the idle thread caps that share
/// at half, since the runtime samples both threads every tick.
pub fn assert_only_busy_threads_count(report: &Value, entry_point: &str, hot_function: &str) {
    let functions = report["hot_functions"].as_array().expect("hot_functions");
    let named = |prefix: &str| {
        functions
            .iter()
            .find(|f| f["name"].as_str().is_some_and(|n| n.starts_with(prefix)))
    };
    assert!(
        named(entry_point).is_none(),
        "{entry_point} only runs on the idle main thread: {report}"
    );
    let share = named(hot_function).map_or(0.0, |f| f["percentage"].as_f64().unwrap_or(0.0));
    assert!(
        share > 50.0,
        "{hot_function} owns the busy thread, {share}%: {report}"
    );
}

/// The result of a memory step the direct backend completed.
pub fn completed(step: &Value) -> &Value {
    step.get("result")
        .or_else(|| step.pointer("/step/result"))
        .unwrap_or_else(|| panic!("direct backend must complete every step: {step}"))
}

/// How long one poll may chase its condition before the test fails. The pass
/// condition is always the observed event, never the clock ([PROF-TESTING]).
const POLL_GUARD: Duration = Duration::from_secs(60);

/// Poll `cpu.snapshot` until the session holds more than `threshold` samples —
/// the same bound the caller asserts later. Each attempt is one awaited
/// service call, the yield between attempts
/// ([PROF-CPU-SNAPSHOT], [PROF-TESTING]).
pub async fn cpu_samples_exceed(service: &ProfilerService, session_id: &str, threshold: i64) {
    tokio::time::timeout(POLL_GUARD, async {
        loop {
            let snapshot = call(
                service,
                methods::CPU_SNAPSHOT,
                json!({ "session_id": session_id }),
            )
            .await;
            if snapshot["total_samples"].as_i64().unwrap_or(0) > threshold {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the CPU session never exceeded {threshold} samples"));
}

/// Poll `memory.snapshot` until `type_name` holds more than `threshold`
/// instances: the fixture grows its heap
/// continuously, so every capture sees growth ([PROF-DOTNET-MEMORY]).
pub async fn memory_count_exceed(
    service: &ProfilerService,
    session: &Value,
    type_name: &str,
    threshold: i64,
) {
    tokio::time::timeout(POLL_GUARD, async {
        loop {
            let step = call(service, methods::MEMORY_SNAPSHOT, session.clone()).await;
            let count = site_count(&completed(&step)["outcome"]["snapshot"], type_name);
            if count > threshold {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{type_name} never grew past {threshold} instances"));
}

/// The instances of `type_name` a snapshot's sites report, zero when absent.
fn site_count(snapshot: &Value, type_name: &str) -> i64 {
    snapshot["sites"].as_array().map_or(0, |sites| {
        sites
            .iter()
            .filter(|site| site["type_name"] == type_name)
            .map(|site| site["count"].as_i64().unwrap_or(0))
            .sum()
    })
}

/// Poll `cpu.list` until the session is no longer active — ended by its
/// duration or by its target's exit ([PROF-CPU-SESSIONS], [PROF-TESTING]).
pub async fn cpu_session_ended(service: &ProfilerService, session_id: &str) {
    tokio::time::timeout(POLL_GUARD, async {
        loop {
            let listed = call(service, methods::CPU_LIST, json!({})).await;
            let active = listed["sessions"].as_array().is_some_and(|sessions| {
                sessions
                    .iter()
                    .any(|session| session["session_id"] == session_id)
            });
            if !active {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the CPU session never ended"));
}
