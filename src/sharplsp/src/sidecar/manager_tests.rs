#![expect(
    clippy::panic_in_result_fn,
    reason = "test code — panics are the correct failure mode; returning Err \
              instead would hide which condition broke"
)]

use super::*;
use anyhow::{Context as _, Result};
use std::path::PathBuf;

/// `command` on the process `PATH`, as [`sidecar_launch`] resolves it.
fn find_on_path(command: &str) -> Option<PathBuf> {
    crate::paths::find_command(command, &std::env::var_os("PATH")?)
}

/// On Unix, `ipc_path` must produce a `.sock` path containing the sidecar name.
#[cfg(unix)]
#[test]
fn ipc_path_unix_ends_with_sock_and_contains_name() {
    let host = &Host::default();
    let path = ipc_path(host, "sharplsp-csharp", &PathBuf::from("/some/workspace"));
    assert!(
        crate::paths::has_extension(&path, &["sock"]),
        "expected path ending in '.sock', got: {path}"
    );
    assert!(
        path.contains("sharplsp-csharp"),
        "expected path to contain 'sharplsp-csharp', got: {path}"
    );
}

/// On Windows, `ipc_path` must produce a named-pipe path starting with `\\.\pipe\`.
#[cfg(windows)]
#[test]
fn ipc_path_windows_starts_with_pipe_prefix_and_contains_name() {
    let path = ipc_path("sharplsp-fsharp", &PathBuf::from(r"C:\workspace"));
    assert!(
        path.starts_with(r"\\.\pipe\"),
        r"expected path starting with '\\.\pipe\', got: {path}"
    );
    assert!(
        path.contains("sharplsp-fsharp"),
        "expected path to contain 'sharplsp-fsharp', got: {path}"
    );
}

#[test]
fn fxhash_is_deterministic() {
    let input = b"hello world";
    assert_eq!(fxhash(input), fxhash(input));
}

#[test]
fn fxhash_different_inputs_produce_different_outputs() {
    assert_ne!(fxhash(b"hello"), fxhash(b"world"));
    assert_ne!(fxhash(b""), fxhash(b"a"));
    assert_ne!(fxhash(b"abc"), fxhash(b"abd"));
}

#[test]
fn fxhash_empty_input() {
    // Should not panic and should return the initial seed after zero iterations.
    let result = fxhash(b"");
    assert_eq!(result, 0x811c_9dc5);
}

#[test]
fn new_stores_name() {
    let host = &Host::default();
    let mgr = SidecarManager::new(host, "test-sidecar", "echo", vec![], "/tmp/test.sock");
    assert_eq!(mgr.name(), "test-sidecar");
}

#[test]
fn new_stores_socket_path() {
    let host = &Host::default();
    let mgr = SidecarManager::new(host, "test", "echo", vec![], "/tmp/my.sock");
    assert_eq!(mgr.socket_path, "/tmp/my.sock");
}

#[tokio::test]
async fn shutdown_prevents_background_respawn() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "unused", vec![], "unused");

    manager.shutdown().await;

    assert!(manager.is_shutting_down());
    let error = manager.request("ping", Vec::new()).await.unwrap_err();
    assert!(error.to_string().contains("shutting down"));
}

#[tokio::test]
async fn health_monitor_runs_once_per_manager() {
    let host = &Host::default();
    let manager = Arc::new(SidecarManager::new(
        host,
        "test",
        "cmd",
        vec![],
        "/tmp/test.sock",
    ));
    let first = tokio::spawn(Arc::clone(&manager).start_health_monitor());
    tokio::task::yield_now().await;
    let second = tokio::time::timeout(
        Duration::from_secs(5),
        Arc::clone(&manager).start_health_monitor(),
    )
    .await;
    assert!(second.is_ok(), "a second monitor returns at once");
    assert!(!first.is_finished(), "the first monitor keeps running");
    first.abort();
}

#[test]
fn name_returns_display_name() {
    let host = &Host::default();
    let mgr = SidecarManager::new(host, "My Sidecar", "cmd", vec![], "/tmp/s.sock");
    assert_eq!(mgr.name(), "My Sidecar");
}

/// `mgr` carries the display `name` and a socket path naming `socket` in it.
fn assert_language_sidecar(mgr: &SidecarManager, name: &str, socket: &str) {
    assert_eq!(mgr.name(), name);
    assert!(
        mgr.socket_path.contains(socket),
        "expected socket_path to contain '{socket}', got: {}",
        mgr.socket_path
    );
}

#[test]
fn csharp_has_correct_name_and_socket_path() {
    let host = &Host::default();
    let mgr = SidecarManager::csharp(host, &PathBuf::from("/workspace"));
    assert_language_sidecar(&mgr, "C# (Roslyn)", "sharplsp-csharp");
}

#[test]
fn fsharp_has_correct_name_and_socket_path() {
    let host = &Host::default();
    let mgr = SidecarManager::fsharp(host, &PathBuf::from("/workspace"));
    assert_language_sidecar(&mgr, "F# (FCS)", "sharplsp-fsharp");
}

#[test]
fn find_on_path_finds_dotnet() -> Result<()> {
    let path = find_on_path("dotnet").context("dotnet must be available for sidecar tests")?;
    assert!(path.is_file());
    Ok(())
}

#[test]
fn find_on_path_returns_none_for_missing_command() {
    let command = format!("sharplsp-missing-command-{}", std::process::id());
    assert!(find_on_path(&command).is_none());
}

#[test]
fn sidecar_launch_prefers_path_tool() {
    let (command, args) = sidecar_launch(
        "dotnet",
        "unused-sidecar-dir",
        "Unused.Sidecar",
        "/tmp/sharplsp-test.sock",
    );
    assert_eq!(command, "dotnet");
    assert_eq!(args, launched_with("/tmp/sharplsp-test.sock"));
}

#[test]
fn sidecar_launch_falls_back_to_dotnet_run() {
    let name = format!("SharpLsp.Missing.Sidecar.{}", std::process::id());
    let command_name = format!("sharplsp-missing-sidecar-{}", std::process::id());
    let subdir = format!("missing-sidecar-dir-{}", std::process::id());

    let (command, args) = sidecar_launch(&command_name, &subdir, &name, "/tmp/sharplsp-test.sock");

    assert_eq!(command, "dotnet");
    assert_eq!(
        args,
        vec![
            "run".to_string(),
            "--project".to_string(),
            format!("src/sidecars/{name}"),
            "--".to_string(),
            "/tmp/sharplsp-test.sock".to_string(),
            "--parent-pid".to_string(),
            std::process::id().to_string(),
        ]
    );
}

/// The arguments every launch source must pass: the endpoint, then this
/// host's PID for the sidecar's parent-death watchdog. Spelled out
/// literally — not via `sidecar_args` — so the contract is what is tested.
/// `[SIDECAR-STARTUP-SPAWN]`, `[SIDECAR-PROCESS-PARENT]` (GitHub #163)
pub(super) fn launched_with(socket: &str) -> Vec<String> {
    vec![
        socket.to_string(),
        "--parent-pid".to_string(),
        std::process::id().to_string(),
    ]
}

#[test]
fn sidecar_launch_uses_legacy_installed_sidecar() -> Result<()> {
    let subdir = format!("sidecar-test-{}", std::process::id());
    let name = format!("SharpLsp.Sidecar.Test{}", std::process::id());
    let exe = create_vsix_sidecar(&subdir, &name)?;

    let (command, args) = sidecar_launch(
        "sharplsp-missing-installed-sidecar",
        &subdir,
        &name,
        "/tmp/sharplsp-test.sock",
    );

    assert_eq!(PathBuf::from(command), exe);
    assert_eq!(args, launched_with("/tmp/sharplsp-test.sock"));

    remove_vsix_sidecar(&subdir, &name)?;
    Ok(())
}

#[test]
fn installed_sidecar_exe_returns_none_for_missing_sidecar() {
    let subdir = format!("sidecar-missing-{}", std::process::id());
    let name = format!("SharpLsp.Sidecar.Missing{}", std::process::id());
    assert!(installed_sidecar_exe(&subdir, &name).is_none());
}

/// The directory the test executable runs from, where a VSIX lays sidecars.
pub(super) fn test_exe_dir() -> Result<PathBuf> {
    Ok(std::env::current_exe()
        .context("current test executable")?
        .parent()
        .context("test executable directory")?
        .to_path_buf())
}

pub(super) fn create_vsix_sidecar(subdir: &str, name: &str) -> Result<PathBuf> {
    let exe_dir = test_exe_dir()?;
    let exe = exe_dir.join(subdir).join(sidecar_exe_name(name));
    let parent = exe.parent().context("sidecar executable parent")?;
    std::fs::create_dir_all(parent).context("create sidecar test directory")?;
    std::fs::write(&exe, b"").context("write sidecar test executable")?;
    Ok(exe)
}

pub(super) fn remove_vsix_sidecar(subdir: &str, name: &str) -> Result<()> {
    let exe_dir = test_exe_dir()?;
    let dir = exe_dir.join(subdir);
    let exe = dir.join(sidecar_exe_name(name));
    if exe.exists() {
        std::fs::remove_file(exe).context("remove sidecar test executable")?;
    }
    if dir.exists() {
        std::fs::remove_dir(dir).context("remove sidecar test directory")?;
    }
    Ok(())
}

fn sidecar_exe_name(name: &str) -> String {
    crate::paths::executable_name(name)
}

#[test]
fn sidecar_launch_uses_env_var_override() {
    use std::fs;

    let dir = std::env::temp_dir().join(format!("sharplsp-env-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("SharpLsp.Sidecar.CSharp");
    fs::write(&exe, b"").unwrap();

    // Implements [SHARPLSP-ARCHITECTURE-EXTENSIONS-SIDECAR-ENV]: SHARPLSP_CSHARP_SIDECAR_PATH overrides all other resolution.
    let (command, args) = sidecar_launch_on(
        &super::path_tests::env_of("SHARPLSP_CSHARP_SIDECAR_PATH", &exe),
        "sharplsp-missing-tool",
        "sidecar-csharp",
        "SharpLsp.Sidecar.CSharp",
        "/tmp/sharplsp-test-env.sock",
    );

    drop(fs::remove_file(&exe));

    assert_eq!(
        PathBuf::from(&command),
        exe,
        "sidecar_launch must use SHARPLSP_CSHARP_SIDECAR_PATH when set"
    );
    assert_eq!(args, launched_with("/tmp/sharplsp-test-env.sock"));
}

/// A wedged sidecar (accepts the request, never answers) must fail the
/// request within its budget and poison the transport so the next request
/// respawns a clean process — not hang the LSP main loop forever.
/// Implements [SHARPLSP-ARCHITECTURE-SIDECARS-TIMEOUT].
#[tokio::test]
async fn request_times_out_and_poisons_the_transport() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "unused-command", vec![], "unused-endpoint");
    // In-memory pipe standing in for a sidecar that never responds. Keep
    // the far end alive — dropping it would EOF the stream and take the
    // "closed connection" path instead of the timeout path.
    let (host_side, _wedged_sidecar_side) = tokio::io::duplex(1024);
    *manager.transport.lock().await = Some(FramedTransport::from_stream(host_side));

    let result = manager
        .request_with_budget("ping", Vec::new(), Duration::from_millis(100))
        .await;

    assert!(result.is_err(), "wedged sidecar must not hang the request");
    assert!(
        manager.transport.lock().await.is_none(),
        "timed-out transport must be dropped so the next request respawns"
    );
}

/// A compiler can die after its process was seen running and before the request is
/// written. It never received that request, so the request goes to a new compiler,
/// once; one it did receive may have been acted on, and is never sent again.
/// Models `retryStep` in `src/proofs/SidecarProtocol.lean`. Tests [SIDECAR-RECOVERY-EXITED].
#[tokio::test]
async fn only_a_request_the_dead_compiler_never_received_goes_to_a_new_one() {
    let host = &Host::default();
    for (method, received) in [
        ("solution/read", false),
        ("textDocument/hover", false),
        ("solution/read", true),
        ("textDocument/hover", true),
    ] {
        let manager = SidecarManager::new(host, "test", "unused-command", vec![], "unused");
        let (held, far_end) = tokio::io::duplex(1024);
        *manager.transport.lock().await = Some(FramedTransport::from_stream(held));
        let dying = async move {
            if received {
                let mut compiler = FramedTransport::from_stream(far_end);
                let _request = compiler.read_envelope().await;
            }
        };
        let asked = manager.request(method, Vec::new());
        let error = if received {
            tokio::join!(asked, dying).0
        } else {
            dying.await;
            asked.await
        };
        let error = format!("{:#}", error.expect_err("no compiler can start here"));
        assert_eq!(
            manager.spawn_retry_after.lock().await.is_some(),
            !received,
            "{method}, received: {received}: a new compiler was started, or was not: {error}"
        );
        assert_eq!(
            error.contains("sidecar closed connection"),
            received,
            "{error}"
        );
        assert!(
            !error.contains("write frame"),
            "never the dead pipe's error: {error}"
        );
        assert!(
            manager.transport.lock().await.is_none(),
            "the dead pipe is gone"
        );
    }
}

/// GitHub #151: two hosts (e.g. two editor windows) on the same workspace
/// must not compute the same IPC endpoint — on Windows the second sidecar
/// finds the single-instance pipe name taken and dies before READY; on
/// Unix it silently deletes and steals the live socket.
#[test]
fn same_workspace_managers_get_distinct_ipc_endpoints() {
    let host = &Host::default();
    let first = SidecarManager::csharp(host, &PathBuf::from("/workspace"));
    let second = SidecarManager::csharp(host, &PathBuf::from("/workspace"));
    assert_ne!(
        first.socket_path, second.socket_path,
        "managers for the same workspace must get unique IPC endpoints (GitHub #151)"
    );
}

/// GitHub #152: a spawn-time failure must engage the same backoff that
/// crash recovery uses — otherwise every semantic LSP request launches a
/// fresh doomed process with zero delay.
#[tokio::test]
async fn spawn_failure_suppresses_immediate_respawn_with_backoff() {
    let host = &Host::default();
    let missing = format!("sharplsp-missing-cmd-{}", std::process::id());
    let manager = SidecarManager::new(host, "test", &missing, vec![], "/tmp/sharplsp-backoff.sock");

    let first = manager.request("ping", Vec::new()).await.unwrap_err();
    assert!(
        !format!("{first:#}").contains("backoff"),
        "first attempt must surface the real spawn failure, got: {first:#}"
    );

    let second = manager.request("ping", Vec::new()).await.unwrap_err();
    assert!(
        format!("{second:#}").contains("backoff"),
        "an immediate respawn after a spawn failure must be suppressed \
         by backoff (GitHub #152), got: {second:#}"
    );
}

/// GitHub #150: when the sidecar dies before READY, the error must carry
/// the child's exit status and point at the sidecar log directory instead
/// of the bare "exited before READY" that made #110 undiagnosable.
#[cfg(unix)]
#[tokio::test]
async fn pre_ready_exit_reports_exit_status_and_log_hint() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "false", vec![], "/tmp/sharplsp-eof.sock");
    let err = manager.request("ping", Vec::new()).await.unwrap_err();
    let message = format!("{err:#}");
    assert!(
        message.contains("exit status"),
        "error must report the child's exit status (GitHub #150), got: {message}"
    );
    assert!(
        message.contains("sharplsp-logs"),
        "error must point at the sidecar log directory (GitHub #150), got: {message}"
    );
}

/// A missed health ping drops the wedged connection itself (the timeout
/// poisons it), and a queued request may connect a replacement before the
/// health loop's crash handling runs. That handling must leave the
/// replacement alone: tearing it down killed the healthy, just-restored
/// compiler and lost the live lint configuration it had been given (Windows
/// `diagnostics-sdk`, PR #632). The connection whose ping failed is still torn
/// down and backed off — a dead pipe drops nothing by itself.
/// Implements [SIDECAR-RECOVERY-BACKOFF] and [SIDECAR-IPC-TIMEOUT].
#[tokio::test]
async fn crash_handling_after_a_missed_ping_spares_the_replacement_connection() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "unused-command", vec![], "unused-endpoint");
    let (wedged, _silent_peer) = tokio::io::duplex(1024);
    *manager.transport.lock().await = Some(FramedTransport::from_stream(wedged));
    let checked = manager.connection();
    let missed = manager.health_check().await;
    assert!(
        missed.is_err(),
        "a sidecar that never answers fails its ping"
    );
    assert!(
        manager.transport.lock().await.is_none(),
        "the timed-out ping already dropped the wedged connection"
    );

    let (replacement, _live_peer) = tokio::io::duplex(1024);
    *manager.transport.lock().await = Some(FramedTransport::from_stream(replacement));
    let _previous = manager.connections.fetch_add(1, Ordering::AcqRel);
    manager.handle_crash(checked).await;
    assert!(
        manager.transport.lock().await.is_some(),
        "the replacement a request connected must survive the old ping's crash handling"
    );
    assert_eq!(
        *manager.backoff.lock().await,
        INITIAL_BACKOFF,
        "a live replacement is no crash: the backoff does not grow"
    );

    manager.handle_crash(manager.connection()).await;
    assert!(
        manager.transport.lock().await.is_none(),
        "the connection whose health check failed is torn down"
    );
    assert_eq!(
        *manager.backoff.lock().await,
        INITIAL_BACKOFF * 2,
        "and backed off before the next spawn"
    );
}

/// `[SIDECAR-IPC-CORRELATION]` (#164): a response carrying a wrong or missing
/// request ID — or a closed/broken stream — must poison and disconnect the
/// transport so no desynced frame can reach a later caller, whereas a compiler
/// refusal carrying the matching ID leaves the transport open.
#[tokio::test]
async fn response_id_mismatch_and_transport_fault_disconnect_while_refusal_stays_open() -> Result<()>
{
    enum ReplyKind {
        Eof,
        MissingId,
        Delta(u32),
    }

    async fn run_case(reply: ReplyKind, error: Option<&str>) -> (bool, bool) {
        let host = &Host::default();
        let manager = SidecarManager::new(host, "test", "unused", vec![], "unused");
        let (host_side, peer_side) = tokio::io::duplex(4096);
        *manager.transport.lock().await = Some(FramedTransport::from_stream(host_side));
        let peer_error = error.map(str::to_owned);
        let peer = tokio::spawn(async move {
            let mut peer_tx = FramedTransport::from_stream(peer_side);
            let Ok(Some(req)) = peer_tx.read_envelope().await else {
                return;
            };
            let id = match reply {
                ReplyKind::Eof => return,
                ReplyKind::MissingId => None,
                ReplyKind::Delta(delta) => Some(req.id.unwrap_or(0).wrapping_add(delta)),
            };
            let env = Envelope {
                id,
                method: None,
                payload: Vec::new(),
                error: peer_error,
            };
            drop(peer_tx.write_envelope(&env).await);
        });
        let result = manager.request("textDocument/hover", Vec::new()).await;
        drop(peer.await);
        let disconnected = manager.transport.lock().await.is_none();
        (result.is_err(), disconnected)
    }

    assert_eq!(
        run_case(ReplyKind::Delta(99), None).await,
        (true, true),
        "mismatched response ID must fail and disconnect transport"
    );
    assert_eq!(
        run_case(ReplyKind::MissingId, None).await,
        (true, true),
        "missing response ID must fail and disconnect transport"
    );
    assert_eq!(
        run_case(ReplyKind::Eof, None).await,
        (true, true),
        "EOF mid-exchange must fail and disconnect transport"
    );
    assert_eq!(
        run_case(ReplyKind::Delta(0), Some("refused")).await,
        (true, false),
        "correlated compiler refusal keeps transport open"
    );
    Ok(())
}

/// `[SIDECAR-HEALTH-ACTIVITY]` (#164): background health pings must never
/// preempt workspace warm-up.
#[test]
fn health_ping_never_preempts_workspace_warmup() {
    let host = &Host::default();
    let manager = SidecarManager::new(host, "test", "unused", vec![], "unused");
    let warmup = manager
        .preemption
        .begin(warm_up::WARM_UP, None)
        .expect("WARM_UP is registered as background work");
    manager.preemption.preempt_for("ping");
    assert!(
        !warmup.token.is_cancelled(),
        "ping polling must not preempt workspace warm-up"
    );
}
