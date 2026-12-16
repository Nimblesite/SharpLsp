//! Switching between two mixed solutions again and again retains no memory:
//! after every switch both compilers announce `ready`, the explorer shows
//! exactly the selected solution's projects, and the resident memory of the
//! host and of each compiler, once warm, stops growing: the last switches stay
//! within an allowance of the first ones. Measured over 30 switches the
//! compilers plateau (F# ~300-340 MB, C# ~220-260 MB, host ~29 MB) with GC dips;
//! a per-switch retention of even 20 MB fails this test. Every F# project carries a
//! type error whose report each switch pulls: a compiler error names the build that
//! made it, so whatever keeps the error keeps that whole build (45 MB a switch).
//! Implements [PERF-PROGRESSIVE-LOAD] (GitHub #563): "do not leak on reload".

use std::collections::BTreeSet;

use super::progressive_load::{PROMPT, Progress, Solution, timed, until_ready};
use super::workspace_diagnostic_protocol::recovery::{owned_apphosts, published_apphost_uri};
use super::*;

/// How many times the editor switches between the two solutions.
const SWITCHES: usize = 12;
/// The switches whose peak is the warm baseline, and the ones compared with it.
const WINDOW: usize = 3;
/// How much a process's last switches may exceed its first ones, in megabytes,
/// before the growth counts as retained: GC timing moves RSS, a leak keeps climbing.
const GROWTH_ALLOWANCE_MB: u64 = 120;
/// Projects of each language in solution A; the rest are B's.
const SPLIT: usize = 2;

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

/// Put a type error in the first file of every project in `names`, beside library calls
/// that make the compiler compare types: that file's check starts the build's type cache.
fn break_projects(root: &Path, names: &[String]) {
    for name in names {
        let source = format!(
            "module {name}.File0\n\nlet broken: int = \"{name}\"\n\n\
             let joined = [ 1..10 ] |> List.map string |> String.concat \",\"\n"
        );
        std::fs::write(root.join(name).join("File0.fs"), source).expect("break the project");
    }
}

/// Pull each project's report and see exactly its one type error.
fn assert_reports_its_errors(client: &mut LspClient, root: &Path, names: &[String]) {
    for name in names {
        let uri = path_to_file_uri(&root.join(name).join("File0.fs"));
        let errors = pull_error_diagnostics(client, &uri, name);
        assert_eq!(errors.len(), 1, "{name} has one error: {errors:?}");
        assert_eq!(errors[0]["code"], "FS0001", "{name}: a type error");
        assert_eq!(errors[0]["range"]["start"]["line"], 2, "{name}: in place");
    }
}

/// Each process's peak over `rounds`.
fn peak(rounds: &[Resident]) -> Resident {
    rounds.iter().fold(
        Resident {
            host: 0,
            csharp: 0,
            fsharp: 0,
        },
        |max, now| Resident {
            host: max.host.max(now.host),
            csharp: max.csharp.max(now.csharp),
            fsharp: max.fsharp.max(now.fsharp),
        },
    )
}

/// The last `WINDOW` switches stay within the allowance over the first `WINDOW`'s peak.
fn assert_no_retained_growth(rounds: &[Resident]) {
    let (warm, last) = (peak(&rounds[..WINDOW]), &rounds[rounds.len() - WINDOW..]);
    for (round, now) in last.iter().enumerate() {
        for (name, before, after) in [
            ("host", warm.host, now.host),
            ("C# compiler", warm.csharp, now.csharp),
            ("F# compiler", warm.fsharp, now.fsharp),
        ] {
            assert!(after > 0, "late round {round}: the {name} is alive");
            assert!(
                after <= before + GROWTH_ALLOWANCE_MB,
                "late round {round}: the {name} retained memory: warm {before} MB -> {after} MB \
                 (every round: {rounds:?})"
            );
        }
    }
}

#[test]
fn switching_solutions_repeatedly_retains_no_memory() {
    require_dotnet();
    let solution = Solution::create();
    solution.release();
    break_projects(&solution.root, &solution.fsharp);
    let a = solution.root.join("A.slnx");
    let b = solution.root.join("B.slnx");
    Solution::write_slnx(
        &solution.root,
        "A.slnx",
        &solution.fsharp[..SPLIT],
        &solution.csharp[..SPLIT],
    );
    Solution::write_slnx(
        &solution.root,
        "B.slnx",
        &solution.fsharp[SPLIT..],
        &solution.csharp[SPLIT..],
    );
    let paths = |fsharp: &[String], csharp: &[String]| -> BTreeSet<String> {
        fsharp
            .iter()
            .chain(csharp)
            .map(|name| solution.project_path(name))
            .collect()
    };
    let in_a = paths(&solution.fsharp[..SPLIT], &solution.csharp[..SPLIT]);
    let in_b = paths(&solution.fsharp[SPLIT..], &solution.csharp[SPLIT..]);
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
    assert_reports_its_errors(&mut client, &solution.root, &solution.fsharp[..SPLIT]);
    let first = resident(&client);
    assert!(
        first.host > 0 && first.csharp > 0 && first.fsharp > 0,
        "{first:?}"
    );
    let mut rounds = Vec::with_capacity(SWITCHES);

    // 2. Every later switch shows the chosen solution and retains nothing.
    for round in 1..=SWITCHES {
        let (target, expected, fsharp) = if round % 2 == 1 {
            (&b, &in_b, &solution.fsharp[SPLIT..])
        } else {
            (&a, &in_a, &solution.fsharp[..SPLIT])
        };
        switch_to(&mut client, target);
        assert_eq!(
            &listed(&mut client, target),
            expected,
            "round {round}: the chosen projects"
        );
        assert_reports_its_errors(&mut client, &solution.root, fsharp);
        rounds.push(resident(&client));
    }
    assert_no_retained_growth(&rounds);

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
