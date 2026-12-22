//! One installation: claim the tool's folder, download, unpack, put in place, with progress
//! the user can cancel. Implements [VERIFY-INSTALL-PROGRESS], [VERIFY-INSTALL-WHOLE].

use std::fs::File;
use std::sync::Arc;

use tracing::{info, warn};

use super::Installer;
use super::catalog::{Pin, Tool};
use super::claim::Claim;
use super::fetch::Fetch;
use super::problem::Problem;
use super::unpack::unpack;
use crate::code_actions::progress::Progress;
use crate::config_verify::VerifierId;

/// The bytes in one megabyte, as download pages count.
const MEGABYTE: u64 = 1_000_000;

/// The share of the progress the download is; unpacking is the rest.
const DOWNLOADED: u64 = 90;

impl Installer {
    /// Install the tool of `system`; the message says why when that failed.
    pub(super) async fn install(&self, system: VerifierId) -> Result<(), String> {
        let title = format!("Installing {}", self.versioned(system));
        let progress = Progress::counted(&self.host, &self.sender, &title, "Starting").await;
        info!(system = system.name(), "installing a checker");
        let done = tokio::select! {
            done = self.work(system, &progress) => done,
            () = progress.cancel().cancelled() => Err(Problem::Cancelled),
        };
        progress.end(&self.host, &self.sender);
        match &done {
            Ok(()) => info!(system = system.name(), "checker installed"),
            Err(problem) => {
                let reason = problem.logged();
                warn!(system = system.name(), reason, "checker not installed");
            }
        }
        done.map_err(|problem| problem.about(self.name(system)))
    }

    /// The steps of an installation. Dropping it leaves nothing unfinished behind.
    async fn work(&self, system: VerifierId, progress: &Progress) -> Result<(), Problem> {
        let tool = self.catalog.tool(system);
        let tool = tool.ok_or_else(|| Problem::Empty(system.name().to_owned()))?;
        let (Some(pin), Some(version)) = (
            tool.pin(&self.catalog.platform),
            tool.folder(&self.catalog.platform),
        ) else {
            return Err(Problem::Empty(tool.executable.clone()));
        };
        let folder = self.folder.as_ref().ok_or(Problem::Homeless)?;
        let claim = Arc::new(Claim::take(folder.join(system.name())).await?);
        if self
            .program(system)
            .is_some_and(|program| program.is_file())
        {
            // Another window installed it while this one waited.
            return Ok(());
        }
        let archive = claim.work("download");
        self.download(pin, File::create(&archive)?, progress)
            .await?;
        progress.report(&self.sender, "Unpacking", DOWNLOADED);
        let unpacked = unpack(&claim, tool, archive).await?;
        claim.place(&unpacked, &tool.program(), &version).await
    }

    /// Download `pin` to `file`, telling `progress` how far it is.
    async fn download(&self, pin: &Pin, file: File, progress: &Progress) -> Result<(), Problem> {
        let mut shown = None;
        let told = |bytes: u64, total: Option<u64>| {
            let share = percent(bytes, total);
            if shown != Some(share) {
                shown = Some(share);
                progress.report(&self.sender, &so_far(bytes, total), share);
            }
        };
        let sink = file;
        Fetch { pin, sink, told }.run().await
    }
}

/// The percentage of the whole installation that `bytes` of `total` stand for.
fn percent(bytes: u64, total: Option<u64>) -> u64 {
    let total = total.unwrap_or_default().max(bytes);
    let share = bytes.saturating_mul(DOWNLOADED).checked_div(total);
    share.unwrap_or_default().min(DOWNLOADED)
}

/// `bytes` of `total` in words.
fn so_far(bytes: u64, total: Option<u64>) -> String {
    let megabytes = |bytes: u64| bytes.checked_div(MEGABYTE).unwrap_or_default();
    match total {
        Some(total) => format!("{} of {} MB", megabytes(bytes), megabytes(total)),
        None => format!("{} MB", megabytes(bytes)),
    }
}

impl Tool {
    /// The name of the folder the pinned file is installed in: a new pin is a new folder.
    pub(super) fn folder(&self, platform: &str) -> Option<String> {
        let mark = self.pin(platform)?.sha256.get(..8)?;
        Some(format!("{}-{mark}", self.version))
    }
}
