//! Switching between two mixed solutions again and again retains no memory:
//! after every switch both compilers announce `ready`, the explorer shows
//! exactly the selected solution's projects, and the resident memory of the
//! host and of each compiler settles back near where the first load left it.
//! Implements [PERF-PROGRESSIVE-LOAD] (GitHub #563): "do not leak on reload".

use std::collections::BTreeSet;

use super::progressive_load::{PROMPT, Progress, Solution, timed, until_ready};
use super::workspace_diagnostic_protocol::recovery::{owned_apphosts, published_apphost_uri};
use super::*;

/// How many times the editor switches between the two solutions.
const SWITCHES: usize = 6;
/// How much a process may grow over its first settled size, in megabytes,
/// before the growth counts as retained: compiler caches warm up, then stay.
const GROWTH_ALLOWANCE_MB: u64 = 200;

/// Resident megabytes of the host, the C# compiler and the F# compiler.
#[derive(Debug, Clone, Copy)]
struct Resident {
    host: u64,
    csharp: u64,
    fsharp: u64,
}

fn resident(client: &LspClient) -> Resident {
    let system = sysinfo::System::new_all().expect("read the process table");
    let megabytes = |pid: sysinfo::Pid| system.process(pid).map_or(0, |p| p.memory() >> 20);
    let compiler = |key: &str| {
        let apphost = published_apphost_uri(key, key);
        owned_apphosts(client, &apphost)
            .first()
            .map_or(0, |pid| megabytes(*pid))
    };
    Resident {
        host: megabytes(sysinfo::Pid::from_u32(client.child.id())),
        csharp: compiler("SHARPLSP_CSHARP_SIDECAR_PATH"),
        fsharp: compiler("SHARPLSP_FSHARP_SIDECAR_PATH"),
    }
}

/// The project paths the explorer lists for `slnx`.
fn listed(client: &mut LspClient, slnx: &Path) -> BTreeSet<String> {
    let mut progress = Progress(Vec::new());
    let (tree, took) = timed(
        client,
        &mut progress,
        "sharplsp/workspaceSymbols",
        json!({"solution": slnx}),
    );
    assert!(took < PROMPT, "the tree answers promptly: {took:?}");
    tree["result"]["projects"]
        .as_array()
        .expect("projects")
        .iter()
        .map(|project| project["path"].as_str().expect("path").to_owned())
        .collect()
}

/// Select `slnx` and wait until both compilers announce `ready` for it.
fn switch_to(client: &mut LspClient, slnx: &Path) {
    let mut progress = Progress(Vec::new());
    let (reply, _) = timed(
        client,
        &mut progress,
        "sharplsp/loadSolution",
        json!({"solutionPath": slnx}),
    );
    assert_eq!(reply["result"]["success"], true, "the pick is accepted");
    until_ready(client, &mut progress);
    let wanted = slnx.to_string_lossy().into_owned();
    for language in ["csharp", "fsharp"] {
        let ready = progress.of(language, "ready");
        assert!(
            ready
                .iter()
                .any(|step| step["solutionPath"] == wanted.as_str()),
            "{language} ready for {wanted}"
        );
        assert!(
            progress.of(language, "failed").is_empty(),
            "{language} never fails"
        );
    }
}

/// Every process stays within the allowance over its first settled size.
fn assert_no_retained_growth(first: Resident, now: Resident, round: usize) {
    for (name, before, after) in [
        ("host", first.host, now.host),
        ("C# compiler", first.csharp, now.csharp),
        ("F# compiler", first.fsharp, now.fsharp),
    ] {
        assert!(after > 0, "round {round}: the {name} is alive");
        assert!(
            after <= before + GROWTH_ALLOWANCE_MB,
            "round {round}: the {name} retained memory: {before} MB -> {after} MB"
        );
    }
}

#[test]
fn switching_solutions_repeatedly_retains_no_memory() {
    require_dotnet();
    let solution = Solution::create();
    solution.release();
    let (half_fs, half_cs) = (solution.fsharp.len() / 2, solution.csharp.len() / 2);
    let a = solution.root.join("A.slnx");
    let b = solution.root.join("B.slnx");
    Solution::write_slnx(
        &solution.root,
        "A.slnx",
        &solution.fsharp[..half_fs],
        &solution.csharp[..half_cs],
    );
    Solution::write_slnx(
        &solution.root,
        "B.slnx",
        &solution.fsharp[half_fs..],
        &solution.csharp[half_cs..],
    );
    let paths = |fsharp: &[String], csharp: &[String]| -> BTreeSet<String> {
        fsharp
            .iter()
            .chain(csharp)
            .map(|name| solution.project_path(name))
            .collect()
    };
    let in_a = paths(&solution.fsharp[..half_fs], &solution.csharp[..half_cs]);
    let in_b = paths(&solution.fsharp[half_fs..], &solution.csharp[half_cs..]);
    assert!(in_a.is_disjoint(&in_b) && !in_a.is_empty() && !in_b.is_empty());

    let mut client = LspClient::spawn_in(Stdio::null(), Some(&solution.root));
    let options = json!({"solutionPicker": true});
    assert_rpc_ok(
        &client.initialize_with_options(json!(path_to_file_uri(&solution.root)), options),
        "initialize",
    );

    // 1. The first load settles, and the explorer lists exactly A.
    switch_to(&mut client, &a);
    assert_eq!(listed(&mut client, &a), in_a, "A's projects, and only A's");
    let settled = resident(&client);
    assert!(
        settled.host > 0 && settled.csharp > 0 && settled.fsharp > 0,
        "{settled:?}"
    );

    // 2. Every later switch shows the chosen solution and retains nothing.
    for round in 1..=SWITCHES {
        let (target, expected) = if round % 2 == 1 {
            (&b, &in_b)
        } else {
            (&a, &in_a)
        };
        switch_to(&mut client, target);
        assert_eq!(
            &listed(&mut client, target),
            expected,
            "round {round}: the chosen projects"
        );
        assert_no_retained_growth(settled, resident(&client), round);
    }

    // 3. Exactly one compiler of each language served every switch.
    for key in [
        "SHARPLSP_CSHARP_SIDECAR_PATH",
        "SHARPLSP_FSHARP_SIDECAR_PATH",
    ] {
        let owned = owned_apphosts(&client, &published_apphost_uri(key, key));
        assert_eq!(
            owned.len(),
            1,
            "{key}: one compiler, never a leaked second one"
        );
    }

    client.shutdown_and_exit();
    client.wait_with_timeout();
}
