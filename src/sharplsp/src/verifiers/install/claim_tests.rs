//! Tests [VERIFY-INSTALL-WHOLE]: a version appears whole or not at all, whatever died before.

use std::time::Duration;

use super::*;

/// Unpack a tool whose text is `text` as the version `version` of `home`, wrapped in a
/// folder of its own when `wrapped`.
async fn install(home: &Path, version: &str, text: &str, wrapped: bool) -> anyhow::Result<()> {
    let claim = Claim::take(home.to_path_buf()).await?;
    let unpacked = claim.work("tool");
    let inside = if wrapped {
        unpacked.join("zeno-1.0/bin")
    } else {
        unpacked.join("bin")
    };
    std::fs::create_dir_all(&inside)?;
    std::fs::write(inside.join("zeno"), text)?;
    Ok(claim
        .place(&unpacked, Path::new("bin/zeno"), version)
        .await?)
}

/// The names in `folder`, sorted.
fn names(folder: &Path) -> anyhow::Result<Vec<String>> {
    let entries = std::fs::read_dir(folder)?.collect::<Result<Vec<_>, _>>()?;
    let names = entries.iter().map(std::fs::DirEntry::file_name);
    let mut names: Vec<_> = names
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    names.sort();
    Ok(names)
}

#[tokio::test]
async fn a_new_version_replaces_the_old_one_and_leaves_nothing_else() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("Bücher").join("zeno");
    install(&home, "1.0-aaaa", "one", true).await?;
    anyhow::ensure!(names(&home)? == [".lock", "1.0-aaaa"]);
    install(&home, "2.0-bbbb", "two", false).await?;
    anyhow::ensure!(names(&home)? == [".lock", "2.0-bbbb"]);
    anyhow::ensure!(std::fs::read_to_string(home.join("2.0-bbbb/bin/zeno"))? == "two");
    install(&home, "2.0-bbbb", "again", true).await?;
    anyhow::ensure!(std::fs::read_to_string(home.join("2.0-bbbb/bin/zeno"))? == "again");
    Ok(())
}

#[tokio::test]
async fn an_archive_without_the_tool_changes_nothing() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("zeno");
    install(&home, "1.0-aaaa", "one", true).await?;
    let claim = Claim::take(home.clone()).await?;
    let unpacked = claim.work("tool");
    std::fs::create_dir_all(unpacked.join("other"))?;
    let placed = claim.place(&unpacked, Path::new("bin/zeno"), "2.0-bbbb");
    let problem = placed.await.err().map(|problem| problem.to_string());
    anyhow::ensure!(problem.as_deref() == Some("the download holds no bin/zeno"));
    drop(claim);
    anyhow::ensure!(
        names(&home)? == [".lock", "1.0-aaaa"],
        "the old version stays"
    );
    Ok(())
}

#[tokio::test]
async fn what_a_dead_process_left_is_cleared() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("zeno");
    std::fs::create_dir_all(home.join(WORK).join("tool/bin"))?;
    std::fs::write(home.join(WORK).join("download"), "half")?;
    let claim = Claim::take(home.clone()).await?;
    anyhow::ensure!(names(&home.join(WORK))?.is_empty());
    drop(claim);
    anyhow::ensure!(names(&home)? == [".lock"]);
    Ok(())
}

#[tokio::test]
async fn a_second_window_waits_for_the_first() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("zeno");
    let first = Claim::take(home.clone()).await?;
    std::fs::write(first.work("download"), "mine")?;
    let second = tokio::spawn(Claim::take(home.clone()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    anyhow::ensure!(!second.is_finished(), "one at a time");
    anyhow::ensure!(std::fs::read_to_string(first.work("download"))? == "mine");
    drop(first);
    let second = tokio::time::timeout(Duration::from_secs(10), second).await??;
    anyhow::ensure!(names(&second?.work(""))?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_folder_that_cannot_be_made_says_so() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let file = root.path().join("tools");
    std::fs::write(&file, "in the way")?;
    let problem = Claim::take(file.join("zeno")).await.err();
    let problem = problem.map_or_default(|problem| problem.to_string());
    anyhow::ensure!(
        problem.starts_with("its folder cannot be written: "),
        "{problem}"
    );
    anyhow::ensure!(std::fs::read_to_string(&file)? == "in the way");
    Ok(())
}
