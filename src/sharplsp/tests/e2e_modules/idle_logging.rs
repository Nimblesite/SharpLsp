//! E2E for #564 [SIDECAR-OBSERVABILITY]: an idle session at the default level writes
//! no per-request IPC lines (the 5 s health-check pings were 95% of the logs),
//! while lifecycle lines stay, and `RUST_LOG=debug` brings the per-request lines
//! back in the host and in both sidecars, which take their level from the host.

use super::*;

const FILES: [(&str, &str); 5] = [
    (
        "Quiet.slnx",
        r#"<Solution><Project Path="CSharp/CSharp.csproj" /><Project Path="FSharp/FSharp.fsproj" /></Solution>"#,
    ),
    (
        "CSharp/CSharp.csproj",
        r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>"#,
    ),
    (
        "CSharp/Library.cs",
        "namespace QuietProbe;\npublic static class Library { public static int Value => 42; }\n",
    ),
    (
        "FSharp/FSharp.fsproj",
        r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup><Compile Include="Library.fs" /></ItemGroup></Project>"#,
    ),
    ("FSharp/Library.fs", "module QuietProbe\nlet value = 42\n"),
];

/// Longer than two 5 s health-check rounds.
const IDLE: Duration = Duration::from_secs(12);

/// Every log file and its text, keyed by file name.
fn logs(temp: &std::path::Path) -> Vec<(String, String)> {
    std::fs::read_dir(temp.join("sharplsp-logs"))
        .expect("the engines write a log directory")
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (
                name,
                std::fs::read_to_string(entry.path()).unwrap_or_default(),
            )
        })
        .collect()
}

/// The log lines written while the warmed session sat idle.
fn idle_lines(temp: &std::path::Path, level: &std::ffi::OsStr) -> Vec<(String, String)> {
    let root = tempfile::tempdir().expect("workspace");
    for (name, text) in FILES {
        let path = root.path().join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("seed");
    }
    let env = [
        ("TMPDIR", temp.as_os_str()),
        ("TEMP", temp.as_os_str()),
        ("TMP", temp.as_os_str()),
        ("RUST_LOG", level),
    ];
    let mut client = LspClient::spawn_in_with_env(Stdio::null(), None, &env);
    drop(client.initialize_with_root(json!(path_to_file_uri(root.path()))));
    for (name, line, character) in [("FSharp/Library.fs", 1, 6), ("CSharp/Library.cs", 1, 21)] {
        let uri = path_to_file_uri(&root.path().join(name));
        client.open_document(&uri, FILES.iter().find(|f| f.0 == name).expect("file").1);
        drop(poll_hover_until_ready(
            &mut client,
            &uri,
            line,
            character,
            Duration::from_mins(3),
        ));
    }
    std::thread::sleep(Duration::from_secs(3));
    let before: Vec<(String, usize)> = logs(temp).into_iter().map(|(n, t)| (n, t.len())).collect();
    std::thread::sleep(IDLE);
    let after = logs(temp);
    client.shutdown_and_exit();
    client.wait_with_timeout();
    after
        .into_iter()
        .flat_map(|(name, text)| {
            let from = before.iter().find(|b| b.0 == name).map_or(0, |b| b.1);
            text.get(from..)
                .unwrap_or_default()
                .lines()
                .map(|line| (name.clone(), line.to_string()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn pings<'a>(lines: &'a [(String, String)], file: &str) -> Vec<&'a str> {
    lines
        .iter()
        .filter(|(name, line)| name.starts_with(file) && line.contains("ping"))
        .map(|(_, line)| line.as_str())
        .collect()
}

#[test]
fn idle_default_logs_omit_health_checks_and_debug_restores_them() {
    require_dotnet();

    // Interaction 1 — default level: the idle session writes no ping lines anywhere,
    // but the session's lifecycle was logged.
    let quiet = tempfile::tempdir().expect("temp");
    let lines = idle_lines(quiet.path(), std::ffi::OsStr::new("info"));
    assert!(pings(&lines, "sharplsp.log").is_empty(), "{lines:#?}");
    assert!(pings(&lines, "sidecar-csharp").is_empty(), "{lines:#?}");
    assert!(pings(&lines, "sidecar-fsharp").is_empty(), "{lines:#?}");
    let all = logs(quiet.path());
    let host = all
        .iter()
        .find(|l| l.0.starts_with("sharplsp.log"))
        .expect("host log");
    assert!(
        host.1.contains("Sidecar process spawned"),
        "lifecycle stays"
    );
    assert!(
        !host.1.contains("\"Sidecar request\""),
        "no per-request lines"
    );
    assert!(
        !host.1.contains("\"target\":\"salsa::"),
        "bare RUST_LOG=info must quiet salsa revision/query chatter"
    );
    for noise in [
        "Opened: ",
        "Document classified",
        "enumerated profilable processes",
    ] {
        assert!(
            !host.1.contains(noise),
            "per-document noise {noise:?} stays debug"
        );
    }
    assert!(
        all.iter().filter(|l| l.0.starts_with("sidecar-")).count() == 2,
        "both sidecars log: {:?}",
        all.iter().map(|l| &l.0).collect::<Vec<_>>()
    );

    // Interaction 2 — debug: the host and both sidecars log every ping again.
    let verbose = tempfile::tempdir().expect("temp");
    let lines = idle_lines(verbose.path(), std::ffi::OsStr::new("debug"));
    assert!(pings(&lines, "sharplsp.log").len() >= 4, "{lines:#?}");
    assert!(pings(&lines, "sidecar-csharp").len() >= 2, "{lines:#?}");
    assert!(pings(&lines, "sidecar-fsharp").len() >= 2, "{lines:#?}");
    let debug_host = logs(verbose.path())
        .into_iter()
        .find(|l| l.0.starts_with("sharplsp.log"))
        .expect("host log");
    assert!(
        debug_host.1.contains("Opened: "),
        "debug restores document lines"
    );
}
