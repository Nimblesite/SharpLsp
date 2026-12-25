//! Tests [VERIFY-INSTALL-PINS] and [VERIFY-INSTALL-FAILURES]: only the pinned bytes ever
//! count as downloaded, however the network behaves.

use std::io;

use super::super::tests::server::{Answer, Server};
use super::*;

/// What the server holds.
const TOOL: &[u8] = b"the bytes of a checker, long enough to be cut in several places";

/// Download `pin`: how it ended, what arrived and what was told.
async fn fetch(pin: &Pin) -> (Result<(), Problem>, Vec<u8>, Vec<(u64, Option<u64>)>) {
    let (mut sink, mut told) = (Vec::new(), Vec::new());
    let progress = |bytes, total| told.push((bytes, total));
    let ended = Fetch {
        pin,
        sink: &mut sink,
        told: progress,
    };
    let ended = ended.run().await;
    (ended, sink, told)
}

#[tokio::test]
async fn a_download_arrives_whole_and_says_how_far_it_is() -> anyhow::Result<()> {
    let server = Server::start(TOOL, &[])?;
    let (ended, arrived, told) = fetch(&server.pin()).await;
    ended?;
    let size = u64::try_from(TOOL.len())?;
    anyhow::ensure!(arrived == TOOL);
    anyhow::ensure!(told.last() == Some(&(size, Some(size))), "{told:?}");
    anyhow::ensure!(server.asked.get() == [0]);
    Ok(())
}

#[tokio::test]
async fn a_cut_download_goes_on_where_it_stopped() -> anyhow::Result<()> {
    let script = [Answer::Cut(10), Answer::Status(503), Answer::Cut(7)];
    let server = Server::start(TOOL, &script)?;
    let (ended, arrived, told) = fetch(&server.pin()).await;
    ended?;
    anyhow::ensure!(arrived == TOOL, "no byte twice, none missing");
    anyhow::ensure!(server.asked.get() == [0, 10, 10, 17]);
    let size = Some(u64::try_from(TOOL.len())?);
    anyhow::ensure!(told.iter().all(|(_, total)| *total == size), "{told:?}");
    Ok(())
}

/// Wherever a download is cut, the server is asked for what `ToolInstall.resume_completes`
/// is proved about. Tests [VERIFY-PROOFS].
#[tokio::test]
async fn a_download_cut_anywhere_arrives_as_it_is_proved_to() -> anyhow::Result<()> {
    let mut downloads = tokio::task::JoinSet::new();
    for row in super::super::tests::proved("downloads", 12)? {
        let cuts: Vec<u8> = serde_json::from_value(row["cuts"].clone())?;
        let mut arrived: Vec<Vec<u8>> = serde_json::from_value(row["arrived"].clone())?;
        let file = arrived.pop().unwrap_or_default();
        let script: Vec<Answer> = cuts.into_iter().map(Answer::Cut).collect();
        let server = Server::start(&file, &script)?;
        let _running = downloads.spawn(async move {
            let (ended, sink, _) = fetch(&server.pin()).await;
            let asked: Vec<usize> = arrived.iter().map(Vec::len).collect();
            (row, ended, sink == file, server.asked.get() == asked)
        });
    }
    while let Some(download) = downloads.join_next().await {
        let (row, ended, whole, asked) = download?;
        ended?;
        anyhow::ensure!(whole && asked, "{row}: whole {whole}, asked {asked}");
    }
    Ok(())
}

#[tokio::test]
async fn a_download_cut_again_and_again_ends_while_it_gets_further() -> anyhow::Result<()> {
    let server = Server::start(TOOL, &[Answer::Cut(5); 6])?;
    let (ended, arrived, _) = fetch(&server.pin()).await;
    ended?;
    anyhow::ensure!(arrived == TOOL, "no byte twice, none missing");
    anyhow::ensure!(server.asked.get() == [0, 5, 10, 15, 20, 25, 30]);
    Ok(())
}

#[tokio::test]
async fn a_server_that_starts_over_never_mixes_two_downloads() -> anyhow::Result<()> {
    let script = [Answer::Cut(10), Answer::Restart, Answer::Whole];
    let server = Server::start(TOOL, &script)?;
    let (ended, arrived, _) = fetch(&server.pin()).await;
    ended?;
    anyhow::ensure!(arrived == TOOL);
    anyhow::ensure!(server.asked.get() == [0, 10, 10]);
    Ok(())
}

#[tokio::test]
async fn other_bytes_are_refused() -> anyhow::Result<()> {
    let server = Server::start(TOOL, &[])?;
    let mut pin = server.pin();
    pin.sha256 = "0".repeat(64);
    let (ended, ..) = fetch(&pin).await;
    let problem = ended.err().map(|problem| problem.to_string());
    let problem = problem.unwrap_or_default();
    anyhow::ensure!(problem.contains("SHA-256 differs"), "{problem}");
    anyhow::ensure!(problem.contains("without being run"), "{problem}");
    anyhow::ensure!(
        server.asked.get() == [0],
        "a wrong file is not asked for twice"
    );
    Ok(())
}

#[tokio::test]
async fn a_missing_file_and_a_server_that_stays_down_say_so() -> anyhow::Result<()> {
    let gone = Server::start(TOOL, &[Answer::Status(404)])?;
    let (ended, arrived, _) = fetch(&gone.pin()).await;
    anyhow::ensure!(matches!(ended, Err(Problem::Refused { status: 404, .. })));
    anyhow::ensure!(arrived.is_empty() && gone.asked.get().len() == 1);
    let down = Server::start(TOOL, &[Answer::Status(500); 9])?;
    let (ended, ..) = fetch(&down.pin()).await;
    let problem = ended.err().map(|problem| problem.to_string());
    anyhow::ensure!(problem.as_deref() == Some("127.0.0.1 answered HTTP 500"));
    anyhow::ensure!(down.asked.get().len() == usize::try_from(ATTEMPTS)?);
    Ok(())
}

#[tokio::test]
async fn an_unreachable_server_names_itself_and_the_remedy() -> anyhow::Result<()> {
    // Nothing listens on a port that was just given back.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let pin = Pin {
        url: format!("http://{closed}/tool"),
        sha256: String::new(),
    };
    let (ended, arrived, _) = fetch(&pin).await;
    let problem = ended.err().map(|problem| problem.to_string());
    let problem = problem.unwrap_or_default();
    anyhow::ensure!(
        problem.starts_with("127.0.0.1 could not be reached"),
        "{problem}"
    );
    anyhow::ensure!(problem.contains("Check "), "{problem}");
    anyhow::ensure!(arrived.is_empty());
    Ok(())
}

/// A disk with room for some bytes.
struct Disk(usize);

impl Write for Disk {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let taken = bytes.len().min(self.0);
        if taken == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0 = self.0.saturating_sub(taken);
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_full_disk_says_so_at_once() -> anyhow::Result<()> {
    let server = Server::start(TOOL, &[])?;
    let pin = server.pin();
    let fetch = Fetch {
        pin: &pin,
        sink: Disk(20),
        told: |_, _| {},
    };
    let problem = fetch.run().await.err().map(|problem| problem.about("Zeno"));
    let expected =
        "Zeno could not be installed: the disk is full. Free some space. Verify again to retry.";
    anyhow::ensure!(problem.as_deref() == Some(expected), "{problem:?}");
    anyhow::ensure!(server.asked.get() == [0], "asking again would not help");
    Ok(())
}
