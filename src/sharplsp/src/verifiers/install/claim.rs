//! The folder of one tool while it is being installed. One process at a time holds it, all
//! work happens beside the finished versions, and a version appears there only whole, by one
//! rename. Implements [VERIFY-INSTALL-WHOLE].

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::problem::Problem;
use crate::paths;

/// How often a folder another window holds is tried again.
const TURN: Duration = Duration::from_millis(200);

/// How often a refused move is tried again.
const SETTLE: u8 = 10;

/// The unfinished work inside a tool's folder.
const WORK: &str = ".unfinished";

/// The exclusive right to change one tool's folder. Letting go removes unfinished work.
#[derive(Debug)]
pub struct Claim {
    /// The tool's folder.
    home: PathBuf,
    /// Held by no other process while this file is open.
    _lock: File,
}

impl Claim {
    /// Wait for `home` to be free, and clear what a process that died left in it.
    pub async fn take(home: PathBuf) -> Result<Self, Problem> {
        std::fs::create_dir_all(&home)?;
        // Windows refuses to lock a file that is open only for appending.
        let options = File::options()
            .create(true)
            .read(true)
            .append(true)
            .open(home.join(".lock"));
        let lock = options?;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => tokio::time::sleep(TURN).await,
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        remove(&home.join(WORK))?;
        std::fs::create_dir(home.join(WORK))?;
        Ok(Self { home, _lock: lock })
    }

    /// A path for unfinished work.
    pub fn work(&self, name: &str) -> PathBuf {
        self.home.join(WORK).join(name)
    }

    /// Make the unpacked folder `from`, which holds `program`, the version `version`, and
    /// remove the versions it replaces.
    pub async fn place(&self, from: &Path, program: &Path, version: &str) -> Result<(), Problem> {
        let whole = holder(from, program)
            .ok_or_else(|| Problem::Empty(program.to_string_lossy().into_owned()))?;
        let place = self.home.join(version);
        remove(&place)?;
        settle(|| std::fs::rename(&whole, &place)).await?;
        for old in folders(&self.home) {
            let kept = [version, WORK]
                .iter()
                .any(|name| paths::has_file_name(&old, name));
            // A version another window still runs may refuse to go; the next install retries.
            if !kept && let Err(error) = std::fs::remove_dir_all(&old) {
                tracing::warn!(%error, "an old version of a checker could not be removed");
            }
        }
        Ok(())
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Err(problem) = remove(&self.home.join(WORK)) {
            tracing::warn!(%problem, "an unfinished install could not be removed");
        }
    }
}

/// Do `change`, again for a moment while it is refused: Windows refuses to move files a virus
/// scanner is still reading.
async fn settle(change: impl Fn() -> std::io::Result<()>) -> std::io::Result<()> {
    for _ in 0..SETTLE {
        match change() {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                tokio::time::sleep(TURN).await;
            }
            done => return done,
        }
    }
    change()
}

/// `folder`, or the one folder in it, whichever holds `program`: archives differ in whether
/// they wrap what they hold.
fn holder(folder: &Path, program: &Path) -> Option<PathBuf> {
    let mut places = std::iter::once(folder.to_path_buf()).chain(folders(folder));
    places.find(|place| place.join(program).is_file())
}

/// The folders directly in `folder`.
fn folders(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let paths = entries.map(|entry| entry.path());
    paths.filter(|path| path.is_dir()).collect()
}

/// Remove `folder` and everything in it, if it exists.
fn remove(folder: &Path) -> Result<(), Problem> {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[path = "claim_tests.rs"]
mod tests;
