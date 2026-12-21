//! Process-not-found and unsupported-runtime refusal tests for the .NET profiler
//! ([PROF-ERRORS], [PROF-PROCESSES-KILL], [PROF-DOTNET-ENGINE-ENDPOINT]).

use super::{engine, error_code, methods, service};
use serde_json::{Value, json};

/// The engine's refusal when the target has no diagnostics endpoint. Only the
/// pre-connect check reports it; a failed connection reports the runtime's own
/// error ([PROF-DOTNET-ENGINE-ENDPOINT]).
const NO_ENDPOINT: &str = "has no .NET diagnostics endpoint";

/// A PID that names no process is `PROCESS_NOT_FOUND` on every PID-taking method —
/// never "no runtime recognises it", which is the answer for a live process of
/// another kind ([PROF-ERRORS], [PROF-PROCESSES-KILL]).
#[tokio::test(flavor = "multi_thread")]
async fn a_pid_that_names_no_process_is_process_not_found_everywhere() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = service(dir.path().to_path_buf());
    let missing = json!({ "pid": 999_999 });
    assert_eq!(
        error_code(&service, methods::KILL, missing.clone()).await,
        -32001
    );
    assert_eq!(
        error_code(&service, methods::CPU_START, missing.clone()).await,
        -32001
    );
    assert_eq!(
        error_code(&service, methods::MEMORY_START, missing).await,
        -32001
    );
    service.shutdown().await;
}

/// A live process no runtime recognises (this test binary) is `UNSUPPORTED_RUNTIME`
/// for every PID-taking command ([PROF-ERRORS]); the engine-level test below proves
/// the refusal comes before any connection ([PROF-DOTNET-ENGINE-ENDPOINT]). Kill refuses it — kill can never reach a
/// process outside the profiler's reach.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_process_no_runtime_recognises_is_unsupported_and_never_killed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let service = service(dir.path().to_path_buf());
    let own = json!({ "pid": std::process::id() });
    assert_eq!(
        error_code(&service, methods::KILL, own.clone()).await,
        -32002
    );
    assert_eq!(
        error_code(&service, methods::MEMORY_START, own.clone()).await,
        -32002
    );
    assert_eq!(error_code(&service, methods::CPU_START, own).await, -32002);
    service.shutdown().await;
}

/// The engine itself refuses a live process with no .NET diagnostics endpoint as
/// `UnsupportedRuntime` before any connection attempt
/// ([PROF-DOTNET-ENGINE-ENDPOINT]). Drives the engine binary directly so the
/// endpoint decision is proven at the engine boundary, not through the service.
#[tokio::test(flavor = "multi_thread")]
async fn the_engine_refuses_a_process_without_a_dotnet_endpoint_before_connecting() {
    let output = std::process::Command::new(engine())
        .args(["cpu", "--pid", &std::process::id().to_string()])
        .output()
        .expect("run the engine");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let last: Value = serde_json::from_str(stdout.lines().last().unwrap_or_default())
        .unwrap_or_else(|error| panic!("one protocol line expected ({error}): {stdout}"));
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_eq!(last["kind"], "failure", "{last}");
    assert_eq!(last["error_kind"], "UnsupportedRuntime", "{last}");
    assert!(
        last["message"]
            .as_str()
            .is_some_and(|m| m.contains(NO_ENDPOINT)),
        "decided before any connection attempt: {last}"
    );
}
