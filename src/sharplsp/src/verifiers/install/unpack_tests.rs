//! Tests [VERIFY-INSTALL-WHOLE] for every kind of download, whole and damaged.

use std::io::Write as _;

use super::super::catalog::Catalog;
use super::super::tests::{ZENO, targz, zip};
use super::*;
use crate::config_verify::VerifierId;

/// The one tool of a catalog that pins it as `kind` with its executable at `executable`.
fn tool(kind: &str, executable: &str) -> anyhow::Result<Tool> {
    let lock = serde_json::json!({ "muro": {
        "name": "Zeno", "version": "1.0", "kind": kind, "executable": executable,
        "package": "Zeno.Tool", "url": "https://zeno.test/", "sha256": "00",
    }});
    let catalog = Catalog::read(&lock.to_string(), "linux-x64".to_owned())?;
    let tool = catalog.tool(VerifierId::Muro).cloned();
    tool.ok_or_else(|| anyhow::anyhow!("no tool"))
}

/// Unpack `bytes` as `tool` and put it in place in a new folder, returning that folder.
async fn install(tool: &Tool, bytes: &[u8]) -> anyhow::Result<(tempfile::TempDir, String)> {
    let root = tempfile::tempdir()?;
    let claim = Arc::new(Claim::take(root.path().join("zeno")).await?);
    let archive = claim.work("download");
    std::fs::write(&archive, bytes)?;
    let unpacked = unpack(&claim, tool, archive).await;
    let placed = match unpacked {
        Ok(folder) => claim.place(&folder, &tool.program(), "1").await,
        Err(problem) => Err(problem),
    };
    let problem = placed.err().map(|problem| problem.to_string());
    Ok((root, problem.unwrap_or_default()))
}

#[tokio::test]
async fn each_kind_ends_in_a_tool_that_can_be_run() -> anyhow::Result<()> {
    let inside = format!("zeno-1.0/{}", paths::executable_name("bin/zeno"));
    for (kind, executable, bytes) in [
        ("file", "zeno", ZENO.as_bytes().to_vec()),
        ("tar.gz", "bin/zeno", targz(&inside, ZENO)?),
        ("zip", "bin/zeno", zip(&inside, ZENO)?),
    ] {
        let tool = tool(kind, executable)?;
        let (root, problem) = install(&tool, &bytes).await?;
        anyhow::ensure!(problem.is_empty(), "{kind}: {problem}");
        let program = root.path().join("zeno/1").join(tool.program());
        anyhow::ensure!(std::fs::read_to_string(&program)? == ZENO, "{kind}");
        #[cfg(unix)]
        {
            let mode = std::fs::metadata(&program)?.permissions();
            let mode = std::os::unix::fs::PermissionsExt::mode(&mode);
            anyhow::ensure!(mode & 0o111 == 0o111, "{kind}: {mode:o}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_damaged_archive_leaves_no_version() -> anyhow::Result<()> {
    let whole = [targz("bin/zeno", ZENO)?, zip("bin/zeno", ZENO)?];
    for (kind, whole) in ["tar.gz", "zip"].into_iter().zip(whole) {
        let half = whole.get(..whole.len().div_ceil(2)).unwrap_or_default();
        for bytes in [half, b"not an archive"] {
            let (root, problem) = install(&tool(kind, "bin/zeno")?, bytes).await?;
            let said = problem.starts_with("the download is damaged: ");
            anyhow::ensure!(said, "{kind}: {problem}");
            anyhow::ensure!(!root.path().join("zeno/1").exists(), "{kind}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_archive_cannot_write_outside_its_folder() -> anyhow::Result<()> {
    let archives = [
        ("tar.gz", targz("../../../escaped", ZENO)?),
        ("zip", zip("../../../escaped", ZENO)?),
    ];
    for (kind, bytes) in archives {
        let (root, problem) = install(&tool(kind, "bin/zeno")?, &bytes).await?;
        anyhow::ensure!(!problem.is_empty(), "{kind}: it holds no tool");
        anyhow::ensure!(!root.path().join("escaped").exists(), "{kind}");
    }
    Ok(())
}

#[tokio::test]
async fn a_package_dotnet_refuses_says_what_dotnet_said() -> anyhow::Result<()> {
    let (root, problem) = install(&tool("dotnet-tool", "zeno")?, b"no package").await?;
    anyhow::ensure!(
        problem.starts_with("dotnet tool install failed: "),
        "{problem}"
    );
    anyhow::ensure!(
        problem.len() > "dotnet tool install failed: ".len(),
        "{problem}"
    );
    anyhow::ensure!(!root.path().join("zeno/1").exists());
    Ok(())
}

#[test]
fn the_first_words_are_the_reason() {
    assert_eq!(
        said("\n  error NU1: broken.  \nmore", "out"),
        "error NU1: broken"
    );
    assert_eq!(said(" \n", "Tool failed\n"), "Tool failed");
    assert_eq!(said("", ""), "it gave no reason");
    let mut sources = Vec::new();
    let written = write!(sources, "{SOURCES}");
    assert!(
        written.is_ok() && SOURCES.contains("<clear />"),
        "no other feed counts"
    );
}
