//! One build is announced once, however slowly its files arrive. Tests [TEST-REACTIVITY-BUILD].

use std::path::Path;

use super::*;

/// One write: the pause before it in milliseconds, and the file.
type Write = (u64, &'static str);

/// How often `writes` are announced.
fn announced(writes: &[Write]) -> anyhow::Result<usize> {
    let folder = tempfile::tempdir()?;
    let root = paths::canonical_buf(folder.path()).unwrap_or_default();
    std::fs::create_dir_all(root.join("bin"))?;
    std::fs::create_dir_all(root.join("obj"))?;
    let (sender, sent) = crossbeam_channel::unbounded();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let mut monitor = BuildMonitor::default();
    monitor.replace(&[root.to_string_lossy().into_owned()], &runtime, &sender);
    std::thread::sleep(Duration::from_millis(300));
    for (pause, file) in writes {
        std::thread::sleep(Duration::from_millis(*pause));
        std::fs::write(root.join(Path::new(file)), file)?;
    }
    std::thread::sleep(Duration::from_secs(4));
    Ok(sent.try_iter().count())
}

#[test]
fn a_slow_build_is_announced_once_and_a_source_edit_never() -> anyhow::Result<()> {
    let list = "obj/App.fsproj.FileListAbsolute.txt";
    let cases: [(&str, &[Write], usize); 5] = [
        (
            "a pause between the assemblies and the end of the build",
            &[
                (0, "bin/FSharp.Core.dll"),
                (900, "bin/App.dll"),
                (900, list),
            ],
            1,
        ),
        (
            "an incremental build that writes no file list",
            &[(0, "bin/App.dll")],
            1,
        ),
        ("no assembly changed, only the list", &[(0, list)], 1),
        (
            "two builds, one after the other",
            &[
                (0, "bin/App.dll"),
                (50, list),
                (2500, "bin/App.dll"),
                (50, list),
            ],
            2,
        ),
        (
            "sources and intermediates",
            &[(0, "App.fs"), (50, "obj/App.dll")],
            0,
        ),
    ];
    for (name, writes, expected) in cases {
        let count = announced(writes)?;
        anyhow::ensure!(count == expected, "{name}: {count}, not {expected}");
    }
    Ok(())
}
