//! Graceful shutdown and hard host death of the REAL sidecars: `[SIDECAR-SHUTDOWN-ACK]`,
//! `[SIDECAR-SHUTDOWN-PROTOCOL]` (GitHub #172), `[SIDECAR-PROCESS-PARENT]` (GitHub #163).
//!
//! The sidecar cancelled the token its own acknowledgement was written with, so
//! the host never received one and every shutdown ended in a hard kill. The host
//! logs how each shutdown ENDED, and that log is the evidence read here.

use super::*;
use std::process::Stdio;

/// Start the host with its stderr in a file. A pipe nobody drains fills while
/// the sidecar loads and stalls the host, and a build node the sidecar started
/// can hold a pipe open long after the host has gone.
fn start_logging_to(log: &tempfile::NamedTempFile) -> LspClient {
    LspClient::spawn_in_with_env(
        Stdio::from(log.reopen().unwrap()),
        None,
        &[("RUST_LOG", std::ffi::OsStr::new("info"))],
    )
}

/// Shut the host down the way an editor does, then read what it logged.
fn shut_down(mut client: LspClient, log: &tempfile::NamedTempFile) -> String {
    client.shutdown_and_exit();
    client.wait_with_timeout();
    std::fs::read_to_string(log.path()).unwrap()
}

/// `sidecar` acknowledged, exited on its own with success, and was never killed.
fn assert_graceful(log: &str, sidecar: &str) {
    let mine: Vec<&str> = log.lines().filter(|line| line.contains(sidecar)).collect();
    let exit = mine
        .iter()
        .find(|line| line.contains("acknowledged shutdown and exited on its own"));
    assert!(
        exit.is_some(),
        "{sidecar} must acknowledge shutdown and exit on its own; its log:\n{}",
        mine.join("\n")
    );
    assert!(
        exit.is_some_and(|line| line.contains("success=true")),
        "{sidecar} must exit zero: {exit:?}"
    );
    assert!(
        !mine.iter().any(|line| line.contains("Killing sidecar")
            || line.contains("did not acknowledge shutdown")),
        "{sidecar} must never be killed; its log:\n{}",
        mine.join("\n")
    );
}

/// The PID the host logged when it spawned `sidecar`.
fn spawned_pid(log: &str, sidecar: &str) -> u32 {
    log.lines()
        .filter(|line| line.contains("Sidecar process spawned") && line.contains(sidecar))
        .find_map(|line| {
            line.split_whitespace()
                .find_map(|field| field.strip_prefix("pid="))
        })
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("the host must log {sidecar}'s spawned PID; log:\n{log}"))
}

/// Whether `pid` names a live process, asked of the OS by that exact PID.
pub(super) fn is_running(pid: u32) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let mut system = System::new().expect("read the process table");
    let _ = system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system
        .process(pid)
        .is_some_and(|process| process.status() != ProcessStatus::Zombie)
}

/// Whether `pid` is gone within `bound`.
fn exits_within(pid: u32, bound: Duration) -> bool {
    let deadline = std::time::Instant::now() + bound;
    while std::time::Instant::now() < deadline {
        if !is_running(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// Every live descendant of `root`, found by walking parent links in the OS
/// process table — never by executable name.
#[cfg(windows)]
fn descendants(root: u32) -> Vec<u32> {
    let links = parent_links();
    let mut tree = vec![root];
    let mut next = 0;
    while let Some(&current) = tree.get(next) {
        let children: Vec<u32> = links
            .iter()
            .filter(|(pid, parent)| *parent == current && !tree.contains(pid))
            .map(|(pid, _)| *pid)
            .collect();
        tree.extend(children);
        next += 1;
    }
    tree.retain(|pid| *pid != root);
    tree
}

/// Every live `(pid, parent pid)` pair in the OS process table.
#[cfg(windows)]
fn parent_links() -> Vec<(u32, u32)> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new().expect("read the process table");
    let _ = system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing(),
    );
    system
        .processes()
        .values()
        .filter_map(|process| Some((process.pid().as_u32(), process.parent()?.as_u32())))
        .collect()
}

/// Unix descendant containment is exercised separately with a held restore.
#[cfg(not(windows))]
fn descendants(_root: u32) -> Vec<u32> {
    Vec::new()
}

/// Kill the host the way a crash or Task Manager does — no shutdown, no
/// drops — and require that `sidecar` dies with it and, on Windows, every
/// process it started too. The held-restore suite below checks Unix group
/// containment. `[SIDECAR-PROCESS-PARENT]`, `[SIDECAR-PROCESS-TREE]` (GitHub #163)
fn assert_dies_with_host(mut client: LspClient, log: &tempfile::NamedTempFile, sidecar: &str) {
    let pid = spawned_pid(&std::fs::read_to_string(log.path()).unwrap(), sidecar);
    assert!(
        is_running(pid),
        "{sidecar} (pid {pid}) is up before the host dies"
    );
    assert_ne!(pid, client.child.id(), "the sidecar is not the host");
    let tree = descendants(pid);

    hard_kill(&mut client);

    assert!(
        exits_within(pid, Duration::from_secs(10)),
        "{sidecar} (pid {pid}) must exit once its host is hard-killed (GitHub #163)"
    );
    assert_no_survivors(&tree, sidecar);
}

/// Skip the editor's shutdown handshake and reap the exact host child.
fn hard_kill(client: &mut LspClient) {
    client.child.kill().unwrap();
    drop(client.child.wait());
}

/// Every process in `tree` exits within the bound.
fn assert_no_survivors(tree: &[u32], sidecar: &str) {
    let survivors: Vec<u32> = tree
        .iter()
        .copied()
        .filter(|child| !exits_within(*child, Duration::from_secs(10)))
        .collect();
    assert!(
        survivors.is_empty(),
        "{sidecar}'s descendants {survivors:?} must die with it (GitHub #163)"
    );
}

#[test]
fn test_fsharp_sidecar_dies_with_a_hard_killed_host() {
    require_dotnet();
    let log = tempfile::NamedTempFile::new().unwrap();
    let (_tmp, root_uri, file_uri, source) = create_fsharp_test_workspace();
    let mut client = start_logging_to(&log);
    drop(client.initialize_with_root(json!(root_uri)));
    client.open_document(&file_uri, &source);
    let ready = poll_hover_until_ready(&mut client, &file_uri, 3, 7, Duration::from_secs(90));
    assert!(
        !ready.is_null(),
        "the F# sidecar answers before its host dies"
    );

    assert_dies_with_host(client, &log, "F# (FCS)");
}

#[test]
fn test_csharp_sidecar_dies_with_a_hard_killed_host() {
    require_dotnet();
    let log = tempfile::NamedTempFile::new().unwrap();
    let (_tmp, root_uri, file_uri, source) = create_test_workspace();
    let mut client = start_logging_to(&log);
    drop(client.initialize_with_root(json!(root_uri)));
    client.open_document(&file_uri, &source);
    let ready = poll_hover_until_ready(&mut client, &file_uri, 3, 14, Duration::from_secs(90));
    assert!(
        !ready.is_null(),
        "the C# sidecar answers before its host dies"
    );

    assert_dies_with_host(client, &log, "C# (Roslyn)");
}

/// A real restore reports its own PID, then stays in `MSBuild` until released.
#[cfg(unix)]
const HELD_RESTORE: &str = r#"<Project>
  <UsingTask TaskName="HoldRestore" TaskFactory="RoslynCodeTaskFactory" AssemblyFile="$(MSBuildToolsPath)/Microsoft.Build.Tasks.Core.dll">
    <ParameterGroup><Root ParameterType="System.String" Required="true" /></ParameterGroup>
    <Task><Code Type="Fragment" Language="cs"><![CDATA[
      var release = System.IO.Path.Combine(Root, "restore.release");
      var launcher = new System.Diagnostics.ProcessStartInfo("/bin/sh", "restore-worker.sh") { UseShellExecute = false, WorkingDirectory = Root };
      using (var starter = System.Diagnostics.Process.Start(launcher)) starter.WaitForExit();
      using (var self = System.Diagnostics.Process.GetCurrentProcess())
          System.IO.File.WriteAllText(System.IO.Path.Combine(Root, "restore.pid"), self.Id.ToString(System.Globalization.CultureInfo.InvariantCulture));
      System.Threading.SpinWait.SpinUntil(() => System.IO.File.Exists(release), 45000);
    ]]></Code></Task>
  </UsingTask>
  <Target Name="TestRestoreContainment" BeforeTargets="Restore">
    <HoldRestore Root="$(MSBuildThisFileDirectory)" />
  </Target>
</Project>"#;

/// Exit the starter so the worker keeps its inherited group without its `MSBuild` ancestry.
#[cfg(unix)]
const RESTORE_WORKER: &str = r#"/bin/sh -c '
  printf "%s\n" "$$" > "$1/restore.worker"
  count=0
  while [ ! -f "$1/worker.release" ] && [ "$count" -lt 450 ]; do
    sleep 0.1
    count=$((count + 1))
  done
' restore-worker "$PWD" </dev/null >/dev/null 2>&1 &
"#;

/// The PID written from inside the fixture's own `MSBuild` restore or its worker.
#[cfg(unix)]
fn held_restore_pid(root: &Path, marker_name: &str) -> u32 {
    let marker = root.join(marker_name);
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Ok(contents) = std::fs::read_to_string(&marker)
            && let Ok(pid) = contents.trim().parse()
        {
            return pid;
        }
        assert!(
            Instant::now() < deadline,
            "the SDK fixture publishes {marker_name}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The process group of this test-owned compiler or SDK process.
#[cfg(unix)]
fn process_group(pid: u32) -> u32 {
    let pid = rustix::process::Pid::from_raw(i32::try_from(pid).expect("Unix PID"))
        .expect("positive PID");
    let group = rustix::process::getpgid(Some(pid)).expect("read the owning process group");
    u32::try_from(group.as_raw_pid()).expect("positive group ID")
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum RestoreExit {
    HostCrash,
    ShutdownTimeout,
    AcknowledgedShutdown,
}

/// [SIDECAR-PROCESS-TREE] Neither a restore nor its detached worker survives shutdown.
#[cfg(unix)]
fn assert_gated_restore_dies(exit: RestoreExit) {
    require_dotnet();
    let log = tempfile::NamedTempFile::new().unwrap();
    let (fixture, root_uri, file_uri, source) = create_test_workspace();
    std::fs::write(fixture.path().join("Directory.Build.targets"), HELD_RESTORE).unwrap();
    std::fs::write(fixture.path().join("restore-worker.sh"), RESTORE_WORKER).unwrap();
    let mut client = start_logging_to(&log);
    assert_rpc_ok(&client.initialize_with_root(json!(root_uri)), "initialize");
    let restore = held_restore_pid(fixture.path(), "restore.pid");
    let worker = held_restore_pid(fixture.path(), "restore.worker");
    let compiler = spawned_pid(&std::fs::read_to_string(log.path()).unwrap(), "C# (Roslyn)");
    let groups = [compiler, restore, worker].map(process_group);
    assert!(
        is_running(restore) && is_running(worker),
        "the restore and its detached worker are both waiting"
    );
    assert_ne!(
        compiler,
        client.child.id(),
        "the compiler is a distinct process"
    );

    let restore_release = fixture.path().join("restore.release");
    match exit {
        RestoreExit::HostCrash => hard_kill(&mut client),
        RestoreExit::ShutdownTimeout => client.shutdown_and_exit(),
        RestoreExit::AcknowledgedShutdown => {
            std::fs::write(&restore_release, "").unwrap();
            client.open_document(&file_uri, &source);
            let ready =
                poll_hover_until_ready(&mut client, &file_uri, 3, 14, Duration::from_secs(90));
            assert!(!ready.is_null(), "the compiler answers after the restore");
            assert!(is_running(worker), "its detached SDK worker is still alive");
            client.shutdown_and_exit();
            client.wait_with_timeout();
            assert_graceful(&std::fs::read_to_string(log.path()).unwrap(), "C# (Roslyn)");
        }
    }
    let survivors: Vec<_> = [restore, worker]
        .into_iter()
        .filter(|pid| !exits_within(*pid, Duration::from_secs(6)))
        .collect();
    // Let a regressed, test-owned restore finish naturally before deleting its fixture.
    std::fs::write(restore_release, "").unwrap();
    std::fs::write(fixture.path().join("worker.release"), "").unwrap();
    for survivor in &survivors {
        assert!(
            exits_within(*survivor, Duration::from_secs(12)),
            "the test released its own processes"
        );
    }
    assert!(
        survivors.is_empty(),
        "restore processes must leave with the compiler without release: {survivors:?}"
    );
    assert!(
        exits_within(compiler, Duration::from_secs(5)),
        "the compiler also exited"
    );
    assert_eq!(
        groups, [compiler; 3],
        "compiler, restore and detached worker share a group owned by the compiler"
    );
}

#[cfg(unix)]
#[test]
fn unix_restore_dies_with_a_hard_killed_host() {
    assert_gated_restore_dies(RestoreExit::HostCrash);
}

#[cfg(unix)]
#[test]
fn unix_restore_dies_when_the_host_times_out_shutting_down_its_compiler() {
    assert_gated_restore_dies(RestoreExit::ShutdownTimeout);
}

#[cfg(unix)]
#[test]
fn unix_restore_worker_dies_after_acknowledged_shutdown() {
    assert_gated_restore_dies(RestoreExit::AcknowledgedShutdown);
}

#[test]
fn test_fsharp_sidecar_acknowledges_shutdown_and_exits_on_its_own() {
    require_dotnet();
    let log = tempfile::NamedTempFile::new().unwrap();
    let (_tmp, root_uri, file_uri, source) = create_fsharp_test_workspace();
    let mut client = start_logging_to(&log);
    drop(client.initialize_with_root(json!(root_uri)));
    client.open_document(&file_uri, &source);

    // `Calculator` on `module Calculator =`: the F# sidecar is up and answering.
    let ready = poll_hover_until_ready(&mut client, &file_uri, 3, 7, Duration::from_secs(90));
    assert!(
        ready["contents"]["value"]
            .as_str()
            .is_some_and(|markdown| markdown.contains("Calculator")),
        "the F# sidecar answers before it is stopped: {ready}"
    );

    assert_graceful(&shut_down(client, &log), "F# (FCS)");
}

#[test]
fn test_csharp_sidecar_acknowledges_shutdown_and_exits_on_its_own() {
    require_dotnet();
    let log = tempfile::NamedTempFile::new().unwrap();
    let (_tmp, root_uri, file_uri, source) = create_test_workspace();
    let mut client = start_logging_to(&log);
    drop(client.initialize_with_root(json!(root_uri)));
    client.open_document(&file_uri, &source);

    // `Calculator` on its class declaration: the C# sidecar is up and answering.
    let ready = poll_hover_until_ready(&mut client, &file_uri, 3, 14, Duration::from_secs(90));
    assert!(
        ready["contents"]["value"]
            .as_str()
            .is_some_and(|markdown| markdown.contains("Calculator")),
        "the C# sidecar answers before it is stopped: {ready}"
    );

    assert_graceful(&shut_down(client, &log), "C# (Roslyn)");
}
