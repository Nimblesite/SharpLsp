//! Why a checker could not be installed, in words that say what to do about it.
//! Implements [VERIFY-INSTALL-FAILURES].

use std::io;

/// One reason. Its text completes "… could not be installed: ".
#[derive(Debug, thiserror::Error)]
pub enum Problem {
    /// Nothing answered.
    #[error("{host} could not be reached. Check your internet connection")]
    Offline {
        /// The server asked.
        host: String,
    },
    /// Nothing answered, and a proxy stands between.
    #[error("{host} could not be reached through your proxy. Check HTTPS_PROXY and NO_PROXY")]
    Proxy {
        /// The server asked.
        host: String,
    },
    /// The server refused.
    #[error("{host} answered HTTP {status}")]
    Refused {
        /// The server asked.
        host: String,
        /// Its status.
        status: u16,
    },
    /// The download ended before all of it came.
    #[error("the download from {host} stopped before it was complete")]
    Interrupted {
        /// The server asked.
        host: String,
    },
    /// The bytes are not the pinned ones.
    #[error(
        "what {host} sent is not the pinned file (its SHA-256 differs), so it was deleted without being run"
    )]
    WrongHash {
        /// The server asked.
        host: String,
    },
    /// No room.
    #[error("the disk is full. Free some space")]
    DiskFull,
    /// The folder tools go to cannot be used.
    #[error("its folder cannot be written: {0}")]
    Folder(#[source] io::Error),
    /// There is no home folder.
    #[error("this account has no home folder to install into")]
    Homeless,
    /// The archive cannot be read.
    #[error("the download is damaged: {0}")]
    Damaged(#[source] io::Error),
    /// The archive is the pinned one, yet does not hold the tool.
    #[error("the download holds no {0}")]
    Empty(String),
    /// The .NET SDK is not there.
    #[error("it is a .NET tool, and the dotnet command could not be run: {0}")]
    NoSdk(String),
    /// The .NET SDK refused.
    #[error("dotnet tool install failed: {0}")]
    Sdk(String),
    /// The HTTP client could not start.
    #[error("no secure connection can be made: {0}")]
    Client(#[source] reqwest::Error),
    /// The user stopped it.
    #[error("it was cancelled")]
    Cancelled,
    /// The host is closing.
    #[error("SharpLsp stopped")]
    Stopped,
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Folder(error),
        }
    }
}

impl Problem {
    /// Whether asking again at once may help: a busy server or a cut connection.
    pub const fn passes(&self) -> bool {
        match self {
            Self::Refused { status, .. } => *status == 429 || *status >= 500,
            Self::Interrupted { .. } => true,
            _ => false,
        }
    }

    /// Why `error` ended the reading of an archive: its bytes, unless the disk is to blame.
    pub fn unpacking(error: io::Error) -> Self {
        use io::ErrorKind::{PermissionDenied, QuotaExceeded, ReadOnlyFilesystem, StorageFull};
        match error.kind() {
            StorageFull | QuotaExceeded | PermissionDenied | ReadOnlyFilesystem => error.into(),
            _ => Self::Damaged(error),
        }
    }

    /// The reason for the log, which never holds what another program said: that may name
    /// the user's folders.
    pub fn logged(&self) -> String {
        match self {
            Self::NoSdk(_) => "the dotnet command could not be run".to_owned(),
            Self::Sdk(_) => "dotnet tool install failed".to_owned(),
            _ => self.to_string(),
        }
    }

    /// The whole message about the tool `name`.
    pub fn about(&self, name: &str) -> String {
        format!("{name} could not be installed: {self}. Verify again to retry.")
    }
}
